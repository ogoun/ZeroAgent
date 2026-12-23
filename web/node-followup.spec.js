import {test,expect} from '@playwright/test';
import {spawnSync} from 'node:child_process';
import {withLocalModel} from './test-model.js';

test('a project grant and a short follow-up preserve the original node goal only in its chat',async({page},info)=>{
  test.setTimeout(80000);
  const calls=[],goal='Проверь обновления для узла photos и установи их, сохрани данные';
  const reply='Установку не запускал. На узле нужен сценарий.';
  const grant='Доступ выдан';
  const button=(panel,name)=>panel.getByRole('button',{name,exact:true});
  await withLocalModel(page,info,(messages,res,tools)=>{
    const last=messages.at(-1),first=last.role!=='tool';
    if(first)calls.push({messages,tools:tools?.map(t=>t.function)||[]});
    const action=first&&calls.length<3?'inventory':
      !first&&calls.length===1&&messages.filter(m=>m.role==='tool').length===1?'report':null;
    if(action)return {index:0,id:'case'+calls.length+action,type:'function',function:{
      name:'operator_task',arguments:JSON.stringify({node:'photos',action})
    }};
    const content=calls.length===1?reply:'done-'+calls.length;
    res.writeHead(200,{'Content-Type':'text/event-stream'});
    for(const [delta,finish_reason] of [[{role:'assistant',content},null],[{},'stop']])
      res.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
    res.end('data: [DONE]\n\n');
  },async({cwd,ready})=>{
    const d=page.getByRole('dialog',{name:'Узлы',exact:true});
    const feed=page.locator('.feed');
    const ask=async text=>{
      await page.getByLabel('Задача',{exact:true}).fill(text);
      await button(page,'Отправить').click();
    };
    const approve=async()=>{
      await expect(page.locator('#prompt')).toBeFocused({timeout:10000});
      await button(page,'Да (y)').click();
    };
    let id;
    const open=async()=>{
      const request=page.waitForRequest(r=>r.url().endsWith('/api/operators'));
      await button(page,'Оператор').click();
      id=(await request).postDataJSON().id;
      await expect(d).toBeVisible();
    };
    const api=op=>page.evaluate(async({id,op})=>(await fetch('/api/operators',{
      method:'POST',headers:{'X-ZeroAgent':sessionStorage.getItem('zeroagent')},body:JSON.stringify({id,op})
    })).json(),{id,op});
    await open();
    const addr=(await d.getByText(/Приём включён/).textContent()).split(' · ')[1];
    const command=(name,args,input)=>spawnSync(process.env.BFG_TEST_BIN||'bfg',['operator',...args],{
      input,cwd,timeout:25000,windowsHide:true,env:{...process.env,ZA_HOME:info.outputPath(name)}
    }).status;
    const connect=async name=>{
      const {invitation}=await api({action:'invite',name});
      expect(command(name,['join','--agent',addr],invitation)).toBe(0);
      expect(command(name,['run','--once','--read-only'])).toBe(0);
      const {binding}=(await api({action:'list'})).nodes.find(n=>n.name===name);
      expect((await api({action:'tags',name,binding,tags:['photos','local']})).error).toBeFalsy();
      return {name,binding};
    };
    const original=await connect('node-original');
    await page.keyboard.press('Escape');
    await ask(goal);
    await expect(button(page,'Нет (N)')).toHaveCount(0);
    await expect(feed).toContainText(reply);
    await ready();
    await ask('/trust');
    await approve();
    await ready();
    await open();
    const assigned=await api({action:'assign',...original,enabled:true});
    expect(assigned.nodes[0].enabled).toBe(true);
    expect(assigned.nodes[0].details.inventory.security_updates).toBe(false);
    expect(command(original.name,['run','--once','--allow-listeners'])).toBe(0);
    await page.keyboard.press('Escape');
    await ask(grant);
    await expect.poll(()=>calls.length).toBe(2);
    const {messages,tools}=calls[1];
    expect(messages.some(m=>m.role==='user'&&m.content.includes(goal))).toBe(true);
    expect(messages.some(m=>m.role==='assistant'&&m.content.includes(reply))).toBe(true);
    expect(messages.at(-1).content).toContain(grant);
    expect(messages.some(m=>m.role==='tool'||m.tool_calls?.length)).toBe(false);
    expect(tools.map(t=>t.name)).toEqual(['operator_task']);
    const {properties}=tools[0].parameters;
    expect(properties.node.enum).toEqual(['node-original','photos']);
    expect(properties.action.enum).toEqual(['inventory','report','service_status',...(assigned.nodes[0].details.inventory.service_paths?['service_paths']:[]),'listeners_once']);
    await expect(feed).toContainText('done-2');
    await ready();
    await expect(feed).toContainText('Диалог с узлом «photos»');
    await expect(feed).not.toContainText('в проекте лежит защищённое место');
    await open();
    expect((await api({action:'tags',...original,tags:['local']})).error).toBeFalsy();
    await connect('node-replacement');
    await page.keyboard.press('Escape');
    await ask('Что осталось сделать?');
    await expect(feed).toContainText('Укажите адресата заново');
    await ready();
    expect(calls).toHaveLength(2);
    await ask('Проверь на узле photos текущее состояние');
    await expect(feed).toContainText('done-3');
    await ready();
    expect(calls[2].tools[0].parameters.properties.node.enum).toEqual(['node-replacement','photos']);
    expect(JSON.stringify(calls[2].messages)).not.toContain(goal);
    await ask('/new');
    await expect(feed).toContainText('Новый разговор');
    await ready();
    await ask('Расскажи о проекте');
    await expect(feed).toContainText('done-4');
    await ready();
    expect(calls[3].tools.map(t=>t.name)).toContain('bash');
    expect(JSON.stringify(calls[3].messages)).not.toContain('photos');
    expect(JSON.stringify(calls[3].messages)).not.toContain(reply);
  },{script:true,trusted:null,operatorListen:'127.0.0.1:0',home:info.outputPath('workspace','profile')});
});
