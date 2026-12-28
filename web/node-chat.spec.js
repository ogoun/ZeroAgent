import {test,expect} from '@playwright/test';
import {spawnSync} from 'node:child_process';
import {withLocalModel} from './test-model.js';

test('route by tag from an untrusted folder without SSH or local tools',async({page},info)=>{
  test.setTimeout(80000);
  const calls=[],results=[],turns=[],button=(box,name)=>box.getByRole('button',{name,exact:true});
  let phase=0;
  const goalTools=[],goalTurns=[];
  await withLocalModel(page,info,(messages,res,tools)=>{
    if(phase){
      goalTools.push(tools.map(t=>t.function.name).sort());
      goalTurns.push(JSON.stringify(messages));
      const step=phase++;
      const call=(name,args)=>({index:0,id:'node'+step,type:'function',function:{name,arguments:JSON.stringify(args)}});
      if(step===1||step===4)return call('plan_update',{items:[{step:'Verify node',status:step===1?'in_progress':'completed'}]});
      if(step===2)return call('operator_task',{node:'photos',action:'inventory'});
    }
    if(phase||messages.at(-1).role==='tool'){
      const content=phase?(phase===4?'STILL OPEN':phase===6?'CANDIDATE':'NODE VERIFIED'):'Ответ принят';
      if(!phase)results.push(String(messages.at(-1).content));
      res.writeHead(200,{'Content-Type':'text/event-stream'});
      for(const [delta,finish_reason] of [[{role:'assistant',content},null],[{},'stop']])
        res.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
      res.end('data: [DONE]\n\n');
      return;
    }
    calls.push(tools.map(t=>t.function));
    turns.push(JSON.stringify(messages));
    if(calls.length===3)return {index:0,id:'case3',type:'function',function:{
      name:'bash',arguments:JSON.stringify({cmd:'echo unexpected-local-execution'})
    }};
    return {index:0,id:'case'+calls.length,type:'function',function:{
      name:'operator_task',arguments:JSON.stringify({node:calls.length===1?'photos':'node-abc123',action:calls.length===1?'inventory':'listeners_once'})
    }};
  },async({cwd,ready})=>{
    const command=(args,stdin,profile=info.outputPath('node'))=>spawnSync(process.env.BFG_TEST_BIN||'bfg',['operator',...args],{
      input:stdin,cwd,timeout:35000,windowsHide:true,env:{...process.env,ZA_HOME:profile}
    });
    const first=page.waitForRequest(r=>r.url().endsWith('/api/operators'));
    await button(page,'Узлы').click();
    let {id}=(await first).postDataJSON();
    const d=page.getByRole('dialog',{name:'Узлы',exact:true});
    const addr=(await d.getByText(/Приём включён/).textContent()).split(' · ')[1];
    const api=op=>page.evaluate(async({id,op})=>(await fetch('/api/operators',{
      method:'POST',headers:{'X-ZeroAgent':sessionStorage.getItem('zeroagent')},body:JSON.stringify({id,op})
    })).json(),{id,op});
    const name='node-abc123';
    const {invitation}=await api({action:'invite',name});
    expect(command(['join','--agent',addr],invitation).status).toBe(0);
    const tick=()=>command(['run','--once','--allow-listeners']);
    expect(tick().status).toBe(0);
    const {nodes:[{binding}]}=await api({action:'list'});
    const {nodes:[node]}=await api({action:'tags',name,binding,tags:['photos','local']});
    expect(node.assigned).toBe(false);
    expect(node.trusted).toBe(false);
    await page.keyboard.press('Escape');
    const ask=async text=>{
      await page.getByLabel('Задача',{exact:true}).fill(text);
      await button(page,'Отправить').click();
    };
    await page.getByLabel('Режим работы').selectOption('auto');
    const goal='Обнови Debian и пакеты на узле Photos, сохрани установленный сервис';
    await ask(goal);
    await expect.poll(()=>results.length,{timeout:12000}).toBe(1);
    await expect(button(page,'Нет (N)')).toHaveCount(0);
    expect(calls[0].map(t=>t.name)).toEqual(['operator_task','zeroagent']);
    const {properties}=calls[0][0].parameters;
    expect(properties.node.enum).toEqual([name,'photos']);
    expect(properties.action.enum).toEqual(['inventory','report','service_status',...(node.details.inventory.service_paths?['service_paths']:[]),'listeners_once']);
    expect(results[0]).toContain('node-abc123');
    await expect(page.locator('.feed')).toContainText('Ответ принят');
    await ready();
    await ask('Проверь порты на узле '+name+' один раз');
    await expect.poll(()=>{
      if(results.length<2)expect(tick().status).toBe(0);
      return results.length;
    },{timeout:13000,intervals:[500,1000]}).toBe(2);
    await expect(button(page,'Нет (N)')).toHaveCount(0);
    expect(calls[1].map(t=>t.name)).toEqual(['operator_task','zeroagent']);
    expect(turns[1]).toContain(goal);
    expect(turns[1]).toContain('Ответ принят');
    expect(results[1]).toContain('"ports"');
    await ready();
    await ask('/evidence');
    await ready();
    const evidence=page.locator('.feed article').filter({hasText:'Проверки · запуск'}).last();
    await expect(evidence).toContainText('Оператор · Проверка слушающих TCP-портов');
    await expect(evidence).toContainText(name);
    await expect(evidence).not.toContainText('Среди последних 100 вызовов команд и изменений не найдено');
    const refresh=page.waitForRequest(r=>r.url().endsWith('/api/operators'));
    await button(page,'Узлы').click();
    id=(await refresh).postDataJSON().id;
    const tasks=()=>api({action:'tasks',name,binding});
    expect((await tasks()).schedules).toEqual([]);
    expect((await tasks()).history.at(-1).report.ports).toBeTruthy();
    const other='node-second';
    const invite=await api({action:'invite',name:other});
    const second=info.outputPath('other');
    expect(command(['join','--agent',addr],invite.invitation,second).status).toBe(0);
    expect(command(['run','--once'],undefined,second).status).toBe(0);
    const bound=(await api({action:'list'})).nodes.find(n=>n.name===other);
    expect((await api({action:'tags',name:other,binding:bound.binding,tags:['local']})).error).toBeFalsy();
    await page.keyboard.press('Escape');
    await ask('Проверь ОС на узле local');
    await expect(page.locator('.feed')).toContainText('Подходят несколько узлов');
    await ready();
    await ask('Проверь ОС на узле photos-2');
    await expect(page.locator('.feed')).toContainText('Нет подключённого узла');
    await ready();
    expect(calls.length).toBe(2);
    await ask('Проверь статус на узле photos');
    await expect.poll(()=>results.length).toBe(3);
    await ready();
    expect(calls[2].map(t=>t.name)).toEqual(['operator_task','zeroagent']);
    expect(turns[2]).not.toContain(goal);
    expect(results[2]).toContain('unknown tool');
    expect(results[2]).not.toContain('unexpected-local-execution');
    phase=1;
    await ask('/goal Проверь ОС на узле photos');
    await expect(page.locator('.feed')).toContainText('NODE VERIFIED',{timeout:15000});
    await ready();
    expect(goalTurns).toHaveLength(6);
    for(const tools of goalTools)expect(tools).toEqual(['operator_task','plan_update','report_progress','zeroagent']);
    expect(goalTurns[2]).toContain(name);
    expect(goalTurns[3]).toContain('Continue the next unfinished step');
    expect(goalTurns[5]).toContain('Check your proposed final answer');
    phase=1;
    await ask('Далее');
    await expect.poll(()=>goalTurns.length,{timeout:15000}).toBe(12);
    await ready();
    for(const tools of goalTools.slice(6))expect(tools).toEqual(['operator_task','plan_update','report_progress','zeroagent']);
    expect(goalTurns[9]).toContain('Continue the next unfinished step');
    expect(goalTurns[11]).toContain('Check your proposed final answer');
    await expect(page.locator('.feed')).not.toContainText('STILL OPEN');
  },{script:true,operatorListen:'127.0.0.1:0',trusted:null});
});

test('a nested profile warns once for local chat and never for node requests',async({page},info)=>{
  let replies=0;
  const home=info.outputPath('workspace','profile');
  const warnings=page.locator('.feed').getByText(/в проекте лежит защищённое место/);
  await withLocalModel(page,info,(_messages,res)=>{
    res.writeHead(200,{'Content-Type':'text/event-stream'});
    const content='ack-local-'+(++replies);
    for(const [delta,finish_reason] of [[{role:'assistant',content},null],[{},'stop']])
      res.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
    res.end('data: [DONE]\n\n');
  },async({ready})=>{
    const ask=async(text,reply)=>{
      await page.getByLabel('Задача',{exact:true}).fill(text);
      await page.getByRole('button',{name:'Отправить',exact:true}).click();
      await expect(page.locator('.feed')).toContainText(reply,{timeout:10000});
      await ready();
    };
    await ask('Проверь ОС на узле photos','Нет подключённого узла');
    await expect(warnings).toHaveCount(0);
    await ask('Добрый день','ack-local-1');
    await expect(warnings).toHaveCount(1);
    await ask('Спасибо','ack-local-2');
    await expect(warnings).toHaveCount(1);
  },{home});
});

for(const group of [false,true])test(group?
  'a delayed second worker joins the same group check beyond the old tool timeout':
  'a stale node reconnects during the same chat request, with no phantom receipt or model retry',async({page},info)=>{
  test.setTimeout(145000);
  const results=[],choices=[],calls=[];
  await withLocalModel(page,info,(messages,res,tools,choice)=>{
    if(messages.at(-1).role==='tool'){
      results.push(String(messages.at(-1).content));
      choices.push({choice,count:tools?.length??0});
      res.writeHead(200,{'Content-Type':'text/event-stream'});
      for(const [delta,finish_reason] of [[{role:'assistant',content:'Ответ '+results.length},null],[{},'stop']])
        res.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
      res.end('data: [DONE]\n\n');
      return;
    }
    calls.push(messages.length);
    return {index:0,id:'probe'+calls.length,type:'function',function:{
      name:'operator_task',arguments:JSON.stringify({node:group?'lab,second':'lab',action:'listeners_once'})
    }};
  },async({cwd,ready})=>{
    const button=name=>page.getByRole('button',{name,exact:true});
    const command=(profile,args,input)=>spawnSync(process.env.BFG_TEST_BIN||'bfg',['operator',...args],{
      input,cwd,timeout:15000,windowsHide:true,env:{...process.env,ZA_HOME:info.outputPath(profile)}
    });
    const tick=name=>expect(command(name,['run','--once','--allow-listeners']).status).toBe(0);
    const open=async()=>{
      const first=page.waitForRequest(r=>r.url().endsWith('/api/operators'));
      await button('Узлы').click();
      const {id}=(await first).postDataJSON();
      await expect(page.getByRole('dialog',{name:'Узлы',exact:true})).toBeVisible();
      return op=>page.evaluate(async({id,op})=>(await fetch('/api/operators',{
        method:'POST',headers:{'X-ZeroAgent':sessionStorage.getItem('zeroagent')},body:JSON.stringify({id,op})
      })).json(),{id,op});
    };
    const ask=async()=>{
      await page.getByLabel('Задача',{exact:true}).fill(group?'Покажи порты на всех узлах проекта':'Покажи порты на узле lab');
      await button('Отправить').click();
    };
    let api=await open();
    const names=group?['lab','second']:['lab'];
    const enrolled=[];
    const {listen}=await api({action:'list'});
    for(const name of names){
      const {invitation}=await api({action:'invite',name});
      expect(command(name,['join','--agent',listen],invitation).status).toBe(0);
      tick(name);
      const {binding}=(await api({action:'list'})).nodes.find(n=>n.name===name);
      enrolled.push({name,binding});
      if(group){
        const {nodes}=await api({action:'assign',name,binding,enabled:true});
        expect(nodes.find(n=>n.name===name).enabled).toBe(true);
      }
    }
    expect((await api({action:'stop',listen})).listen).toBeNull();
    await page.keyboard.press('Escape');
    // Let the real controller clock pass the 45 second freshness threshold.
    await new Promise(resolve=>setTimeout(resolve,46000));
    if(!group){
      await ask();
      await expect.poll(()=>results.length,{timeout:10000}).toBe(1);
      await ready();
      expect(results[0]).toContain('"offline"');
      expect(results[0]).not.toContain('"batch"');
      expect(choices[0].choice==='none'||choices[0].count===0).toBe(true);
      await expect(page.locator('.feed')).toContainText('последний сеанс Оператора');
    }
    api=await open();
    for(const entry of enrolled)expect((await api({action:'tasks',...entry})).schedules).toEqual([]);
    expect((await api({action:'start',listen})).listen).toBe(listen);
    if(group)tick('lab');
    await page.keyboard.press('Escape');
    await ask();
    await expect(page.locator('.feed')).toContainText('ждём подключения Оператора',{timeout:10000});
    if(group){
      await expect(page.locator('.feed')).toContainText('second · ждём подключения');
      // Keep just the first worker alive past the old 45 s tool deadline.
      for(let i=0;i<4;i++){
        await new Promise(resolve=>setTimeout(resolve,12000));
        tick('lab');
      }
      expect(results).toHaveLength(0);
    }
    const expected=group?1:2;
    await expect.poll(()=>{
      if(results.length<expected)for(const name of names)tick(name);
      return results.length;
    },{timeout:17000,intervals:[500,1000]}).toBe(expected);
    expect(results.at(-1).match(/"ports"/g)).toHaveLength(names.length);
    expect(calls).toHaveLength(expected);
    if(group)await expect(page.locator('.feed')).toContainText('Успешно 2/2');
    await ready();
    api=await open();
    for(const entry of enrolled)expect((await api({action:'tasks',...entry})).history).toHaveLength(1);
    await page.keyboard.press('Escape');
  },{script:true,operatorListen:'127.0.0.1:0',trusted:group?false:null});
});
