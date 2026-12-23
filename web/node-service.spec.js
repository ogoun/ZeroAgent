import {test,expect} from '@playwright/test';
import {spawnSync} from 'node:child_process';
import {writeFileSync} from 'node:fs';
import {withLocalModel} from './test-model.js';

test('ask which nodes have a service without project trust, but confirm a recipe even in auto',async({page},info)=>{
  test.setTimeout(80000);
  const calls=[],results=[],feed=page.locator('.feed');
  const service=process.platform==='win32'?'EventLog':'systemd-journald';
  const observation=process.platform==='win32'?'Get-Service':'uname -s';
  const script=process.platform==='win32'?"Write-Output 'node-sample'; exit 7":"printf 'node-sample'; exit 7";
  const actions=[
    {node:'*',action:'service_status',service},
    {node:'*',action:'recipe_once',recipe:'verify'},
    {node:'lab',action:'recipe_once',recipe:'verify'},
    {node:'lab',action:'recipe_once',recipe:'verify'},
    ...[observation,script,script].map(command=>({node:'lab',action:'command',command})),
  ];
  const btn=name=>page.getByRole('button',{name,exact:true});
  await withLocalModel(page,info,(messages,res,tools)=>{
    if(messages.at(-1).role!=='tool'){
      const index=calls.length;
      calls.push(tools.map(t=>t.function));
      return {index:0,id:'case'+index,type:'function',function:{name:'operator_task',arguments:JSON.stringify(actions[index])}};
    }
    results.push(messages.at(-1).content);
    res.writeHead(200,{'Content-Type':'text/event-stream'});
    for(const [delta,finish_reason] of [[{role:'assistant',content:'answered-'+results.length},null],[{},'stop']])
      res.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
    res.end('data: [DONE]\n\n');
  },async({cwd,ready})=>{
    const ask=async text=>{
      await page.getByLabel('Задача',{exact:true}).fill(text);
      await btn('Отправить').click();
    };
    const catalog=info.outputPath('recipes.toml');
    writeFileSync(catalog,"[commands]\nverify='exit 7'\n",{mode:0o600});
    const command=(name,args,input)=>spawnSync(process.env.BFG_TEST_BIN||'bfg',['operator',...args],{
      input,cwd,timeout:20000,windowsHide:true,env:{...process.env,ZA_HOME:info.outputPath(name)}
    }).status;
    const tick=name=>command(name,['run','--once','--allow-listeners','--recipes',catalog]);
    const open=page.waitForRequest(r=>r.url().endsWith('/api/operators'));
    await btn('Оператор').click();
    let id=(await open).postDataJSON().id;
    const api=op=>page.evaluate(async({id,op})=>(await fetch('/api/operators',{
      method:'POST',headers:{'X-ZeroAgent':sessionStorage.getItem('zeroagent')},body:JSON.stringify({id,op})
    })).json(),{id,op});
    const addr=(await page.getByText(/Приём включён/).textContent()).split(' · ')[1];
    const names=['lab','second'];
    for(const name of names){
      const {invitation}=await api({action:'invite',name});
      expect(command(name,['join','--agent',addr],invitation)).toBe(0);
      expect(tick(name)).toBe(0);
    }
    const lab=(await api({action:'list'})).nodes.find(n=>n.name==='lab');
    const tasks=async()=>{
      const opening=page.waitForRequest(r=>r.url().endsWith('/api/operators'));
      await btn('Оператор').click();
      id=(await opening).postDataJSON().id;
      await expect(page.getByRole('dialog',{name:'Узлы',exact:true})).toBeVisible();
      const state=await api({action:'tasks',name:'lab',binding:lab.binding});
      await page.keyboard.press('Escape');
      return state;
    };
    expect(lab.trusted).toBe(false);
    await page.keyboard.press('Escape');
    await ask('На каких узлах работает служба '+service+'?');
    await expect.poll(()=>calls.length).toBe(1);
    expect(calls[0].map(t=>t.name)).toEqual(['operator_task']);
    expect(calls[0][0].parameters.properties.action.enum).toEqual(['service_status']);
    await expect.poll(()=>{
      if(!results.length)for(const name of names) expect(tick(name)).toBe(0);
      return results.length;
    },{timeout:18000,intervals:[650,1200]}).toBe(1);
    await expect(btn('Нет (N)')).toHaveCount(0);
    await expect(feed).toContainText('answered-1',{timeout:10000});
    await ready();
    for(const name of names)expect(results[0]).toContain(name);
    if(process.platform==='win32')expect(results[0].match(/running/g)).toHaveLength(2);
    await ask('Повтори поиск');
    await expect(feed).toContainText('answered-2');
    expect(results[1]).not.toContain('queued');
    await ready();
    await page.getByLabel('Режим работы').selectOption('auto');
    await ask('Выполни сценарий verify на узле lab');
    await expect(btn('Нет (N)')).toBeFocused();
    await expect(feed).toContainText('Узел «lab». Запустить локальный сценарий «verify» один раз');
    expect(tick('lab')).toBe(0);
    await btn('Нет (N)').click();
    await expect(feed).toContainText('answered-3');
    await ready();
    const afterDenial=await tasks();
    expect(afterDenial.schedules).toHaveLength(0);
    expect(afterDenial.history).toHaveLength(1);
    expect(afterDenial.history[0].job.kind.service).toBe(service);
    await ask('Запусти verify ещё раз на узле lab');
    await expect(btn('Нет (N)')).toBeFocused();
    await btn('Да (y)').click();
    await expect(feed).toContainText('answered-4');
    await ready();
    expect((await tasks()).schedules).toHaveLength(1);
    expect(tick('lab')).toBe(0);
    expect((await tasks()).history.at(-1).report.exit.code).toBe(7);
    const poll=()=>command('lab',['run','--once']);
    const finish=async count=>{
      await expect.poll(()=>{
        if(results.length<count)expect(poll()).toBe(0);
        return results.length;
      },{timeout:17000,intervals:[600,1200]}).toBe(count);
      await expect(feed).toContainText('answered-'+count);
      await ready();
    };
    expect(poll()).toBe(0);
    await ask('Проверь службы на узле lab');
    await finish(5);
    expect(calls[4][0].parameters.properties.action.enum).toContain('command');
    expect(results[4]).toContain(process.platform==='win32'?'EventLog':'Linux');
    await expect(btn('Нет (N)')).toHaveCount(0);
    const before=(await tasks()).history.length;
    await ask('Выполни тест на узле lab');
    await expect(btn('Нет (N)')).toBeFocused();
    await expect(feed).toContainText('[lab]');
    await expect(feed).toContainText(script);
    expect(poll()).toBe(0);
    await btn('Нет (N)').click();
    await expect(feed).toContainText('answered-6');
    await ready();
    expect((await tasks()).history).toHaveLength(before);
    expect((await tasks()).schedules).toHaveLength(0);
    await ask('Запусти тест ещё раз на узле lab');
    await expect(btn('Нет (N)')).toBeFocused();
    await btn('Да (y)').click();
    await finish(7);
    expect(results[6]).toContain('node-sample');
    await expect(feed).toContainText('ненулевой код выхода');
    await expect(feed).toContainText('Код выхода 7');
    const after=await tasks();
    expect(after.history.at(-1).report.exit.code).toBe(7);
    expect(JSON.stringify(after)).not.toContain('node-sample');
  },{script:true,trusted:null,operatorListen:'127.0.0.1:0'});
});
