import {test, expect} from '@playwright/test';
import {DatabaseSync} from 'node:sqlite';
import {readdirSync} from 'node:fs';
import {join} from 'node:path';
import {withLocalModel} from './test-model.js';

const title='Подготовить оглавление и проверить главы учебника по заявке №14';
const items=['Список','Сверка','Порядок','Номера','Проверка'].map((step,i)=>({
  step,status:i?'pending':'in_progress'
}));

for(const [kind,args,notice,label] of [
  ['extra title',{items,task:title},'local_title','План сохранён локально'],
  ['reference without revision',{items,task:'k:'+'A'.repeat(26)},'invalid_link','Для связи с задачей'],
  ['title with revision',{items,task:title,rev:1},'invalid_link','Для связи с задачей'],
  ['two active steps',{items:[...items,{step:'Итог',status:'in_progress'}],task:title},'invalid_status','только один шаг'],
]){
  test('plan_update — '+kind,async({page},info)=>{
    const outputs=[];
    const completed=items.map(x=>({...x,status:'completed'}));
    await withLocalModel(page,info,(messages,response)=>{
      const last=messages.findLast(m=>m.role==='tool');
      if(last)outputs.push(last.content);
      if(outputs.length<2)return {index:0,id:'case'+outputs.length,type:'function',
        function:{name:'plan_update',arguments:JSON.stringify(outputs.length?{items:completed}:args)}};
      response.writeHead(200,{'Content-Type':'text/event-stream'});
      for(const [delta,finish_reason] of [[{role:'assistant',content:'Сверка закончена'},null],[{},'stop']])
        response.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
      response.end('data: [DONE]\n\n');
    },async({home,ready})=>{
      await page.setViewportSize({width:390,height:780});
      await page.getByLabel('Задача',{exact:true}).fill('Покажи этапы сверки и отметь их завершение');
      await page.getByLabel('Отправить',{exact:true}).click();
      await expect(page.locator('.feed')).toContainText('Сверка закончена');
      await ready();
      const root=join(home,'projects');
      const db=new DatabaseSync(join(root,readdirSync(root)[0],'journal.db'),{readOnly:true});
      try{
        const events=db.prepare("SELECT kind,payload FROM events WHERE kind IN ('plan.updated','tool.finished','plan.synced') ORDER BY seq").all();
        const get=k=>events.filter(e=>e.kind===k).map(e=>JSON.parse(e.payload));
        const plans=get('plan.updated'),tools=get('tool.finished');
        const local=notice==='local_title';
        console.log('plan results',kind,tools.map(t=>t.is_error),plans.length,outputs.length);
        expect(tools.map(t=>t.is_error)).toEqual([!local,false]);
        expect(plans.map(p=>p.items)).toEqual(local?[items,completed]:[completed]);
        expect(plans.every(p=>!('task' in p)&&!('rev' in p))).toBe(true);
        expect(get('plan.synced')).toHaveLength(0);
        expect(tools.map(t=>t.plan_notice)).toEqual([notice,undefined]);
        expect(outputs).toHaveLength(2);
        if(local)expect(outputs[0]).toContain('local plan');
        if(notice==='invalid_link')expect(outputs[0]).toContain('omit task and rev');
        expect(outputs[1]).toContain('plan 5/5');
        const rows=page.locator('.feed details summary').filter({hasText:'plan_update'});
        await expect(rows).toHaveCount(2);
        await expect(rows.first()).toContainText(label);
        await expect(rows.last()).toContainText('Завершено');
        await expect(page.locator('.feed')).not.toContainText(title);
        await rows.first().click();
        await expect(rows.first().locator('..')).toContainText(/#\d+ → #\d+/);
        expect(await page.evaluate(()=>document.body.scrollWidth<=innerWidth)).toBe(true);
        await page.reload();
        await expect(page.locator('.feed details summary').filter({hasText:label})).toHaveCount(1);
      }finally{db.close()}
    },{script:true});
  });
}
