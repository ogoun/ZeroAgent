import {test,expect} from '@playwright/test';
import {spawnSync} from 'node:child_process';
import {readdirSync} from 'node:fs';
import {DatabaseSync} from 'node:sqlite';
import {withLocalModel} from './test-model.js';

for(const pause of [true,false])test('recover an interrupted command once, without false refusal, saved pause '+pause,async({page},info)=>{
  test.setTimeout(125000);
  const calls=[], name='lab', feed=page.locator('.feed');
  const btn=name=>page.getByRole('button',{name,exact:true});
  const ask=async text=>{
    await page.getByLabel('Задача',{exact:true}).fill(text);
    await btn('Отправить').click();
  };
  const worker=(args,input,profile='worker')=>spawnSync(process.env.BFG_TEST_BIN||'bfg',['operator',...args],{
    input,cwd:info.outputPath('workspace'),timeout:20000,windowsHide:true,
    env:{...process.env,ZA_HOME:info.outputPath(profile)}
  }).status;
  let id,addr,binding;
  const open=async()=>{
    const opened=page.waitForRequest(r=>r.url().endsWith('/api/operators'));
    await btn('Оператор').click();
    id=(await opened).postDataJSON().id;
    return (await page.getByText(/Приём включён/).textContent()).split(' · ')[1];
  };
  const api=op=>page.evaluate(async({id,op})=>(await fetch('/api/operators',{
    method:'POST',headers:{'X-ZeroAgent':sessionStorage.getItem('zeroagent')},body:JSON.stringify({id,op})
  })).json(),{id,op});
  const tasks=()=>api({action:'tasks',name,binding});
  const model=(messages,res)=>{
    const n=calls.push(messages);
    if(pause&&n===1)return {index:0,id:'inventory',type:'function',function:{
      name:'operator_task',arguments:JSON.stringify({node:'*',action:'inventory'})
    }};
    if(n===(pause?2:1))return {index:0,id:'case1',type:'function',function:{
      name:'operator_task',arguments:JSON.stringify({node:name,action:'command',command:'pwd'})
    }};
    res.writeHead(200,{'Content-Type':'text/event-stream'});
    for(const [delta,finish_reason] of [[{role:'assistant',content:'Ответ принят'},null],[{},'stop']])
      res.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
    res.end('data: [DONE]\n\n');
  };
  await withLocalModel(page,info,model,async({crash,home})=>{
    addr=await open();
    const {invitation}=await api({action:'invite',name});
    expect(worker(['join','--agent',addr],invitation)).toBe(0);
    expect(worker(['run','--once'])).toBe(0);
    binding=(await api({action:'list'})).nodes[0].binding;
    const {revision}=await api({action:'assign',name,binding,enabled:true});
    const config=await api({action:'manage',revision,edit:{kind:'override',names:[name],mode:'auto'}});
    expect(config.nodes[0].automatic).toBe(true);
    if(pause){
      const {invitation}=await api({action:'invite',name:'second'});
      expect(worker(['join','--agent',addr],invitation,'second')).toBe(0);
      expect(worker(['run','--once'],undefined,'second')).toBe(0);
      const second=(await api({action:'list'})).nodes.find(x=>x.name==='second');
      await api({action:'assign',name:'second',binding:second.binding,enabled:true});
    }
    await page.keyboard.press('Escape');
    if(pause){
      // Real contact expiry. Only the first worker checks in again.
      await new Promise(resolve=>setTimeout(resolve,46000));
      expect(worker(['run','--once'])).toBe(0);
    }
    await ask('Проверь текущий каталог на всех узлах проекта');
    const root=home+'/projects';
    const db=new DatabaseSync(root+'/'+readdirSync(root)[0]+'/journal.db',{readOnly:true});
    try {
      const started=db.prepare("SELECT count(*) n FROM events WHERE kind='tool.started'");
      await expect.poll(()=>started.get().n).toBe(pause?2:1);
      if(pause)expect(calls[1].at(-1).content).toContain('"online":false');
      // Capture the same durable pause request as closing bfg mid-command.
      // tool.started precedes dispatch. Crash only after the actual durable enqueue.
      await open();
      await expect.poll(async()=>(await tasks()).schedules?.length,{timeout:15000}).toBe(1);
      await page.keyboard.press('Escape');
      if(pause){
        await btn('Пауза').click();
        const paused=db.prepare("SELECT count(*) n FROM events WHERE kind='control.ack'");
        await expect.poll(()=>paused.get().n).toBeGreaterThan(0);
      }
    } finally {db.close();}
    await crash(); // only this fixture's bfg instance
  },{script:true,operatorListen:'127.0.0.1:0'});

  await withLocalModel(page,info,model,async({ready})=>{
    expect(await open()).toBe(addr);
    expect((await tasks()).schedules).toHaveLength(1);
    expect(worker(['run','--once'])).toBe(0);
    if(pause)expect(worker(['run','--once'],undefined,'second')).toBe(0);
    await expect.poll(async()=>(await tasks()).history?.length).toBe(1);
    await page.keyboard.press('Escape');
    const resume=async()=>{
      await ask('/resume');
      const row=page.locator('.choices details');
      await row.locator('summary').click();
      await row.getByRole('button',{name:/Продолжить/}).click();
    };
    if(pause){
      await resume();
      await expect(feed).toContainText('Пауза (command)');
      await ready();
    }
    await resume();
    await expect(page.getByText(/Действие уже выполнено/).first()).toBeVisible();
    await page.locator('.choices').getByRole('button',{name:pause?'n':'y',exact:true}).click();
    await expect(feed).toContainText('предыдущая команда · код выхода 0');
    await expect(feed).toContainText('Ответ принят');
    await ready();
    expect(calls).toHaveLength(pause?3:2);
    const context=calls.at(-1).map(m=>m.content).join('\n');
    expect(context).toContain(pause?'No permission was refused':'marked this action as done after interruption');
    expect(context).toContain('Current Operator contacts: '+(pause?'2/2':'1/1'));
    if(pause)expect(context.indexOf('"online":false')).toBeLessThan(context.lastIndexOf('Current Operator contacts: 2/2'));
    expect(context).toContain('["lab",{"exit":0}]');
    await open();
    expect((await tasks()).schedules).toEqual([]);
    expect((await tasks()).history).toHaveLength(1);
    await page.keyboard.press('Escape');
  },{script:true,trusted:true,operatorListen:addr});
});
