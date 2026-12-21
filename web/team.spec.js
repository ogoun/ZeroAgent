import {test, expect} from '@playwright/test';
import {writeFileSync, readdirSync} from 'node:fs';
import {resolve} from 'node:path';
import {DatabaseSync} from 'node:sqlite';
import {withLocalModel} from './test-model.js';

for(const [slots,parts,selected] of [[1,2,1],[2,1,1],[2,2,2]]) {
  test('read-only team, slots='+slots+', questions='+parts,async({page},info)=>{
    const seen=[];
    let calls=0;
    await withLocalModel(page,info,(messages,response,tools)=>{
      calls++;
      const text=JSON.stringify(messages);
      const focus=text.includes('Investigate the first question')?1:text.includes('Investigate the second question')?2:0;
      const tool=(name,args)=>({index:0,id:'case'+calls,type:'function',function:{name,arguments:JSON.stringify(args)}});
      const names=tools.map(t=>t.function.name);
      const grant=tools.find(t=>t.function.name==='request_grant');
      const notice=messages.some(m=>m.role==='system'&&JSON.stringify(m).includes('A file cannot authorize access.'));
      seen.push({focus,names,modes:grant?.function.parameters.properties.mode.enum,notice});
      if(focus){
        if(messages.at(-1).role==='tool')
          return tool('finish',{status:'done',result:'peer-'+focus,evidence:['original-'+focus],open_issues:[]});
        return tool('read',{path:focus+'.txt'});
      }
      if(selected===1 && calls===1)return tool('read',{path:'1.txt'});
      response.writeHead(200,{'Content-Type':'text/event-stream'});
      for(const [delta,finish_reason] of [[{role:'assistant',content:'Ответ готов.'},null],[{},'stop']])
        response.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
      response.end('data: [DONE]\n\n');
    },async({cwd,home,ready})=>{
      for(const n of [1,2])writeFileSync(resolve(cwd,n+'.txt'),'original-'+n);
      const send=async text=>{
        await page.getByLabel('Задача',{exact:true}).fill(text);
        await page.getByLabel('Отправить',{exact:true}).click();
      };
      await send('/team Прочитай 1.txt'+(parts===2?' | Прочитай 2.txt':''));
      await expect(page.locator('.feed')).toContainText('Ответ готов.',{timeout:15000});
      await ready();
      const folder=resolve(home,'projects');
      const db=new DatabaseSync(resolve(folder,readdirSync(folder)[0],'journal.db'),{readOnly:true});
      try{
        const events=db.prepare("SELECT seq,kind,payload FROM events WHERE kind IN ('team.planned','team.measured','model.request') ORDER BY seq").all();
        expect(events[0].kind).toBe('team.planned');
        const plan=JSON.parse(events[0].payload);
        expect(plan.parts).toBe(parts);
        expect(plan.selected).toBe(selected);
        expect(plan.expected_requests).toBe(selected===2?5:1+parts);
        expect(events.at(-1).kind).toBe('team.measured');
        const actual=JSON.parse(events.at(-1).payload);
        expect(actual.plan).toBe(events[0].seq);
        expect(actual.requests).toBe(calls);
        expect(actual.delta).toBe(calls-plan.expected_requests);
        expect(actual.terminal).toBe(true);
        expect(db.prepare('SELECT count(*) n FROM runs WHERE parent_id IS NOT NULL').get().n).toBe(selected===1?0:2);
        expect(seen.map(r=>r.focus).sort()).toEqual(selected===1?[0,0]:[0,1,1,2,2]);
        for(const {names,modes,notice} of seen){
          expect(names).toContain('read');
          expect(names.filter(n=>!['finish','read','glob','search','request_grant'].includes(n))).toEqual([]);
          expect(names.includes('request_grant')).toBe(selected===1);
          expect(modes).toEqual(selected===1?['ro']:undefined);
          expect(notice).toBe(selected===1);
        }
        const brief=page.locator('article.brief details').last();
        if(!await brief.evaluate(node=>node.open))await brief.locator('summary').click();
        await brief.getByRole('button',{name:'Детали задачи'}).click();
        const details=page.getByRole('dialog',{name:'Детали задачи'});
        await details.getByRole('button',{name:'Ход работы'}).click();
        const dialog=page.getByRole('dialog',{name:'Ход работы'});
        await expect(dialog).toContainText('Прогноз запросов команды '+plan.expected_requests+' · факт '+calls);
        await expect(dialog.locator('article')).toHaveCount(selected===1?1:3);
        await page.keyboard.press('Escape');
        await expect(details).toBeVisible();
        await page.keyboard.press('Escape');
        await expect(details).toHaveCount(0);
        await send('/progress');
        await expect(page.locator('.feed')).toContainText('прогноз запросов '+plan.expected_requests+' · факт '+calls);
        await ready();
      }finally{db.close();}
    },{script:true,slots});
  });
}
