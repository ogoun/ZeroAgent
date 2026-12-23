import {test, expect} from '@playwright/test';
import {DatabaseSync} from 'node:sqlite';
import {readFileSync,writeFileSync,readdirSync} from 'node:fs';
import {resolve} from 'node:path';
import {withLocalModel} from './test-model.js';

test('an edit rule survives a page reload but stays within one file and task',async({page},info)=>{
  test.setTimeout(50000);
  const a='note.txt',b='second.txt';
  const read=path=>['read',{path}],edit=(path,old,value)=>['edit',{path,old,new:value}];
  const steps=[read(a),edit(a,'before','middle'),read(a),edit(a,'middle','after'),
    read(b),edit(b,'before','denied'),null,read(a),edit(a,'after','next'),null];
  let n=0;
  await withLocalModel(page,info,(_,response)=>{
    const step=steps[n++];
    if(step)return {index:0,id:'case'+n,type:'function',function:{name:step[0],arguments:JSON.stringify(step[1])}};
    response.writeHead(200,{'Content-Type':'text/event-stream'});
    for(const [delta,finish_reason] of [[{role:'assistant',content:'Готово'},null],[{},'stop']])
      response.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
    response.end('data: [DONE]\n\n');
  },async({cwd,home,ready})=>{
    const contents=()=>[a,b].map(file=>readFileSync(resolve(cwd,file),'utf8'));
    for(const file of [a,b])writeFileSync(resolve(cwd,file),'before');
    const send=async text=>{
      await page.getByLabel('Задача',{exact:true}).fill(text);
      await page.getByLabel('Отправить',{exact:true}).click();
    };
    const mode=page.getByLabel('Режим работы');
    await mode.selectOption('ask');
    await expect(mode).toHaveValue('ask');
    await ready();
    await page.setViewportSize({width:390,height:780});
    await send('Измени два файла');
    const button=name=>page.getByRole('button',{name,exact:true});
    const no=button('Нет (N)'),rule=button('Создать правило'),once=button('Один раз (y)');
    await expect(page.locator('#prompt')).toBeFocused();
    const reason=page.getByLabel('Причина отказа');
    await reason.fill('передумал');
    await expect(rule).toBeDisabled();
    await expect(once).toBeDisabled();
    await reason.clear();
    await rule.click();
    await expect(page.locator('.answer')).toContainText('файла note.txt');
    await page.reload();
    await expect(page.locator('.answer')).toContainText('до паузы или конца задачи');
    await expect(page.locator('#prompt')).toBeFocused();
    await expect(rule).toHaveCount(0);
    expect(contents()).toEqual(['before','before']);
    await button('Да (y)').click();
    await expect.poll(()=>n,{timeout:15000}).toBe(6);
    await expect(rule).toBeVisible();
    await expect(page.locator('#prompt')).toBeFocused();
    expect(contents()).toEqual(['after','before']);
    expect(await page.evaluate(()=>document.documentElement.scrollWidth)).toBe(390);
    await no.click();
    await ready();
    await send('Продолжи с первым файлом');
    await expect(once).toBeVisible();
    expect(contents()).toEqual(['after','before']);
    await once.click();
    await ready();
    expect(contents()).toEqual(['next','before']);
    const folder=resolve(home,'projects');
    const db=new DatabaseSync(resolve(folder,readdirSync(folder)[0],'journal.db'),{readOnly:true});
    try{
      const rows=db.prepare("SELECT id,response FROM interrupts WHERE kind='approval' ORDER BY rowid").all();
      expect(rows).toHaveLength(4);
      const answers=rows.map(row=>JSON.parse(row.response));
      expect(answers.map(x=>x.approved)).toEqual([true,true,false,true]);
      expect(answers.map(x=>x.file_rule)).toEqual([rows[0].id,rows[0].id,undefined,undefined]);
    }finally{db.close();}
  },{script:true});
});
