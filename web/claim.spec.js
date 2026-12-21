import {test,expect} from '@playwright/test';
import {DatabaseSync} from 'node:sqlite';
import {readdirSync} from 'node:fs';
import {resolve} from 'node:path';
import {withLocalModel} from './test-model.js';

test('claim links the final answer to one plan and command, fails closed on damaged evidence',async({page},info)=>{
  let turns=0;
  const call=(name,args)=>({index:0,id:'claim'+turns,type:'function',function:{name,arguments:JSON.stringify(args)}});
  await withLocalModel(page,info,(_,response)=>{
    turns++;
    const step=status=>call('plan_update',{items:[{step:'Verify',status}]});
    if(turns===1)return step('in_progress');
    if(turns===2)return call('bash',{cmd:'echo VERIFIED'});
    if(turns===3)return step('completed');
    response.writeHead(200,{'Content-Type':'text/event-stream'});
    for(const [delta,finish_reason] of [[{role:'assistant',content:'DONE. Fake check #1000'},null],[{},'stop']])
      response.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
    response.end('data: [DONE]\n\n');
  },async({home,ready})=>{
    const draft=page.getByLabel('Задача',{exact:true});
    await draft.fill('/goal --plan ["Verify"] echo VERIFIED :: Check private test body');
    await draft.press('Enter');
    await expect(page.locator('.feed')).toContainText('Fake check #1000');
    await ready();
    await page.setViewportSize({width:390,height:844});
    await page.reload();await ready();
    await draft.fill('Черновик');
    const folder=resolve(home,'projects');
    const db=new DatabaseSync(resolve(folder,readdirSync(folder)[0],'journal.db'));
    try{
      const latest=kind=>db.prepare("SELECT seq FROM events WHERE kind=? ORDER BY seq DESC LIMIT 1").get(kind).seq;
      const tool=kind=>db.prepare("SELECT seq FROM events WHERE kind=? AND json_extract(payload,'$.name')='bash'").get(kind).seq;
      const expected={plan:String(latest('plan.updated')),command:String(tool('tool.started')),receipt:String(tool('tool.finished')),answer:String(latest('turn.finished')),done:String(latest('run.status')),files:0};
      await page.getByLabel('Меню',{exact:true}).click();
      const response=page.waitForResponse(r=>r.url().endsWith('/api/settings')&&r.request().postDataJSON().evidence);
      await page.locator('nav button[title="/evidence"]').click();
      const r=await response;
      const raw=await r.text();
      for(const value of ['Fake check','private test body',home])expect(raw).not.toContain(value);
      expect(JSON.parse(raw).claim).toEqual(expected);
      const d=page.getByRole('dialog',{name:'План и проверки'});
      await expect(d).toContainText('Критерии /goal выполнены');
      await expect(d).toContainText('Ответ #'+expected.answer);
      await expect(d).toContainText('квитанция #'+expected.receipt);
      await page.screenshot({path:info.outputPath('claim390.png')});
      for(const [name,text] of [['Команда #'+expected.command,'echo VERIFIED'],['План #'+expected.plan,'План · версия #'+expected.plan]]){
        await d.getByRole('button',{name,exact:true}).click();
        await expect(d.locator('p:focus')).toContainText(text);
      }
      await page.keyboard.press('Escape');
      await expect(draft).toHaveValue('Черновик');
      const read=()=>page.evaluate(async body=>{
        const reply=await fetch('/api/settings',{method:'POST',headers:{'X-ZeroAgent':sessionStorage.getItem('zeroagent')},body});
        if(!reply.ok)throw Error('settings failed');
        return (await reply.json()).claim;
      },r.request().postData());
      for(const [part,set] of [
        ['done','tainted=1'],['answer',"actor='model'"],['plan',"payload=json_set(payload,'$.items[0].step','other')"],
        ['command',"payload=json_set(payload,'$.arguments.cwd','other')"],
        ['command',"payload=json_set(payload,'$.arguments.cmd','echo OTHER')"],
        ['receipt',"payload=json_set(payload,'$.exit_code',1)"],['receipt',"payload=json_set(payload,'$.call_id','other')"],
      ]){
        const seq=Number(expected[part]);
        const original=db.prepare('SELECT payload,actor,tainted FROM events WHERE seq=?').get(seq);
        db.prepare('UPDATE events SET '+set+' WHERE seq=?').run(seq);
        try{expect(await read(),part+' '+set).toBeUndefined()}
        finally{db.prepare('UPDATE events SET payload=?,actor=?,tainted=? WHERE seq=?').run(original.payload,original.actor,original.tainted,seq)}
      }
      expect(await read()).toEqual(expected);
      expect(turns).toBe(4);
    }finally{db.close()}
  },{script:true});
});
