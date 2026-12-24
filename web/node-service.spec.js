import {test,expect} from '@playwright/test';
import {spawnSync} from 'node:child_process';
import {writeFileSync} from 'node:fs';
import {withLocalModel} from './test-model.js';

test('ask which nodes have a service without project trust, but confirm a recipe even in auto',async({page},info)=>{
  test.setTimeout(80000);
  const calls=[],results=[],requests=[],feed=page.locator('.feed');
  const service=process.platform==='win32'?'EventLog':'systemd-journald';
  const observation=process.platform==='win32'?'Get-Service':'uname -s';
  const script=process.platform==='win32'?"Write-Output 'node-sample'; exit 7":"printf 'node-sample'; exit 7";
  const multiline=script.replace('; ','\n');
  const actions=[
    {node:'*',action:'service_status',service},
    {node:'*',action:'recipe_once',recipe:'verify'},
    {node:'lab',action:'recipe_once',recipe:'verify'},
    {node:'lab',action:'recipe_once',recipe:'verify'},
    {node:'lab',action:'command',command:observation},
    // The local parser joined the two fields. Refusal and acceptance must
    // both bind to the exact same script that a well-formed call would use.
    {node:'lab',action:'command">'+script},
    {node:'lab',action:'command">'+script},
    {node:'lab',action:'command',command:multiline},
    {node:'lab',action:'command',command:script},
    {node:'archive',action:'inventory'},
  ];
  const btn=name=>page.getByRole('button',{name,exact:true});
  await withLocalModel(page,info,(messages,res,tools)=>{
    if(messages.at(-1).role!=='tool'){
      const index=calls.length;
      calls.push(tools.map(t=>t.function));
      requests.push(messages.at(-1).content);
      return {index:0,id:'case'+index,type:'function',function:{name:'operator_task',arguments:JSON.stringify(actions[index])}};
    }
    if(calls.length===6||calls.length===7){
      const last=messages.findLast(m=>m.role==='assistant'&&m.tool_calls?.length);
      expect(JSON.parse(last.tool_calls[0].function.arguments)).toEqual({node:'lab',action:'command',command:script});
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
    const lookup=feed.locator('article.tool details').last();
    await expect(lookup.locator('summary')).toContainText('Успешно 2/2');
    await lookup.locator('summary').click();
    await expect(lookup).toContainText('Состояние службы · '+service+' · Все подходящие узлы');
    await ready();
    for(const name of names)expect(results[0]).toContain(name);
    if(process.platform==='win32')expect(results[0].match(/running/g)).toHaveLength(2);
    await ask('Повтори поиск');
    await expect(feed).toContainText('answered-2');
    expect(results[1]).not.toContain('queued');
    await ready();
    await page.getByLabel('Режим работы').selectOption('auto');
    await ask('Выполни сценарий verify на узле lab');
    await expect(page.locator('#prompt')).toBeFocused();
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
    await expect(page.locator('#prompt')).toBeFocused();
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
    const observationRow=feed.locator('article.tool details').last();
    await observationRow.locator('summary').click();
    await expect(observationRow).toContainText('Команда · Цель lab');
    await expect(observationRow.locator('code')).toHaveText(observation);
    await expect(observationRow).toContainText('Код выхода 0');
    expect(calls[4][0].parameters.properties.action.enum).toContain('command');
    expect(results[4]).toContain(process.platform==='win32'?'EventLog':'Linux');
    await expect(btn('Нет (N)')).toHaveCount(0);
    const before=(await tasks()).history.length;
    await ask('Выполни тест на узле lab');
    await expect(page.locator('#prompt')).toBeFocused();
    await expect(feed).toContainText('[lab]');
    await expect(feed).toContainText(script);
    expect(poll()).toBe(0);
    await btn('Нет (N)').click();
    await expect(feed).toContainText('answered-6');
    await ready();
    expect((await tasks()).history).toHaveLength(before);
    expect((await tasks()).schedules).toHaveLength(0);
    await ask('Запусти тест ещё раз на узле lab');
    await expect(page.locator('#prompt')).toBeFocused();
    await btn('Да (y)').click();
    await finish(7);
    expect(results[6]).toContain('node-sample');
    await expect(feed).toContainText('ненулевой код выхода');
    await expect(feed.locator('article.tool summary').last()).toContainText('lab · Команда');
    await expect(feed).toContainText('Код выхода 7');
    const after=await tasks();
    expect(after.history.at(-1).report.exit.code).toBe(7);
    expect(JSON.stringify(after)).not.toContain('node-sample');

    // Both workers belong to an auto group. A node override takes precedence.
    const d=page.locator('dialog.operators');
    const card=name=>d.locator('li').filter({hasText:name});
    await btn('Оператор').click();
    await d.getByLabel('Выбрать узел lab',{exact:true}).check();
    await d.getByLabel('Выбрать узел second',{exact:true}).check();
    await btn('Создать группу').click();
    await d.getByLabel('Название группы').fill('Лаборатория');
    await d.getByLabel('Режим группы').selectOption('auto');
    await expect(d.locator('.directory-warning')).toBeVisible();
    await btn('Сохранить').click();
    await expect(d.getByRole('button',{name:'Без подтверждений',exact:true})).toHaveCount(2);
    await d.getByLabel('Сортировка').selectOption('name');
    await d.getByLabel('По возрастанию').click();
    await expect(d.locator('li').first()).toContainText('second');
    await card('second').getByRole('button',{name:'Без подтверждений'}).click();
    await d.getByLabel('Режим узла').selectOption('confirm');
    await btn('Сохранить').click();
    await expect(card('second')).toContainText('Индивидуально');
    await d.getByLabel('Все режимы').selectOption('auto');
    await expect(d.locator('li')).toHaveCount(1);
    await expect(card('lab')).toContainText('Лаборатория');
    await btn('Сбросить').click();
    await expect(d.locator('li')).toHaveCount(2);
    await page.keyboard.press('Escape');
    await page.getByLabel('Режим работы').selectOption('ask');
    await expect(page.getByLabel('Режим работы')).toHaveValue('ask');
    expect(poll()).toBe(0);
    // Local shell remains in Ask. The app label can coincide with a managed
    // node, so a reinstall without an explicit destination requires a choice.
    const reinstall='Всё, узел переустановлен на нужный сервер, начинай проверку lab и связанных с ним пакетов.';
    await ask(reinstall);
    await expect(page.locator('#request')).toContainText('На каком узле выполнить задачу');
    await expect(btn('second')).toBeVisible();
    expect(calls).toHaveLength(7);
    await page.keyboard.press('Escape');
    await ready();
    expect(calls).toHaveLength(7);
    await ask(reinstall);
    await btn('lab').click();
    await finish(8);
    expect(requests[7]).toContain(reinstall);
    expect(calls[7].map(t=>t.name)).toEqual(['operator_task']);
    expect(calls[7][0].parameters.properties.node.enum).toEqual(['lab']);
    const executed=feed.locator('article.tool details').last();
    await executed.locator('summary').click();
    await expect(executed.locator('code')).toBeVisible();
    expect(await executed.locator('code').textContent()).toBe(multiline);
    await expect(executed.locator('code')).toHaveCSS('white-space','pre-wrap');
    await expect(executed).toContainText('Код выхода 7');
    await expect(executed).not.toContainText('127.0.0.1');
    expect(results[7]).toContain('node-sample');
    expect(calls[7].find(t=>t.name==='operator_task').description).toContain('Health alone cannot prove data preservation');
    await expect(btn('Нет (N)')).toHaveCount(0);
    await btn('Оператор').click();
    await d.getByLabel('Все группы').selectOption({label:'Лаборатория'});
    await btn('Настройки группы').click();
    await expect(d).toContainText('Индивидуальные настройки сохранятся · 1');
    await d.getByLabel('Режим группы').selectOption('confirm');
    await btn('Сохранить').click();
    await expect(card('lab')).toContainText('С подтверждением');
    await page.keyboard.press('Escape');
    await ask('Проведи тест на узле lab');
    await expect(page.locator('#prompt')).toBeFocused();
    await page.keyboard.press('Space');
    await page.keyboard.press('Enter');
    await expect(btn('Нет (N)')).toBeVisible();
    await btn('Нет (N)').click();
    await ready();
    expect((await tasks()).history).toHaveLength(after.history.length+1);
    await btn('Оператор').click();
    await expect(card('second').locator('.node-ip')).toContainText('127.0.0.1');
    const search=d.getByRole('searchbox');
    await search.fill('127.0.0.');
    await search.press('Enter');
    await expect(d.getByRole('button',{name:'Сбросить'})).toBeVisible();
    await expect(d.locator('li')).toHaveCount(2);
    await d.getByLabel('Сортировка').selectOption('address');
    await card('second').getByRole('button',{name:'Переименовать'}).click();
    const input=d.getByLabel('Новое имя узла');
    await expect(input).toHaveValue('second');
    await input.fill('LAB');
    await btn('Сохранить').click();
    await expect(d).toContainText('Имя занято другим узлом');
    await input.fill('archive');
    await input.press('Enter');
    await expect(card('archive')).toContainText('Лаборатория');
    await expect(card('archive')).toContainText('Индивидуально');
    expect(tick('second')).toBe(0);
    await page.keyboard.press('Escape');
    await ask('Проверь возможности на узле archive');
    await expect(feed).toContainText('answered-10');
    await ready();
    expect(results[9]).toContain('archive');
    expect(results[9]).not.toContain('127.0.0.1');
    expect(JSON.stringify(calls[9])).not.toContain('127.0.0.1');
  },{script:true,trusted:null,operatorListen:'127.0.0.1:0'});
});

test('conflicting command fields explain the stall without sending anything to the Operator',async({page},info)=>{
  test.setTimeout(50000);
  const feed=page.locator('.feed');
  const btn=name=>page.getByRole('button',{name,exact:true});
  const replies=[];
  let turns=0;
  await withLocalModel(page,info,(messages)=>{
    if(messages.at(-1).role==='tool')replies.push(messages.at(-1).content);
    return {index:0,id:'bad'+(++turns),type:'function',function:{
      name:'operator_task',arguments:JSON.stringify({node:'lab',action:'command">echo first',command:'echo second'})
    }};
  },async({cwd,ready})=>{
    const command=(args,input)=>spawnSync(process.env.BFG_TEST_BIN||'bfg',['operator',...args],{
      input,cwd,timeout:15000,windowsHide:true,env:{...process.env,ZA_HOME:info.outputPath('lab')}
    }).status;
    const open=async()=>{
      const opening=page.waitForRequest(r=>r.url().endsWith('/api/operators'));
      await btn('Оператор').click();
      const id=(await opening).postDataJSON().id;
      await expect(page.getByRole('dialog',{name:'Узлы',exact:true})).toBeVisible();
      return op=>page.evaluate(async({id,op})=>(await fetch('/api/operators',{
        method:'POST',headers:{'X-ZeroAgent':sessionStorage.getItem('zeroagent')},body:JSON.stringify({id,op})
      })).json(),{id,op});
    };
    const api=await open();
    const addr=(await page.getByText(/Приём включён/).textContent()).split(' · ')[1];
    const {invitation}=await api({action:'invite',name:'lab'});
    expect(command(['join','--agent',addr],invitation)).toBe(0);
    expect(command(['run','--once'])).toBe(0);
    const {binding}=(await api({action:'list'})).nodes.find(n=>n.name==='lab');
    await page.keyboard.press('Escape');
    await page.getByLabel('Задача',{exact:true}).fill('Проверь службы на узле lab');
    await btn('Отправить').click();
    await expect(feed).toContainText('не дошёл до узла',{timeout:20000});
    await ready();
    expect(turns).toBe(8);
    expect(replies[0]).toContain('separate JSON fields');
    await expect(btn('Нет (N)')).toHaveCount(0);
    const tasks=await (await open())({action:'tasks',name:'lab',binding});
    expect(tasks.history).toHaveLength(0);
    expect(tasks.schedules).toHaveLength(0);
    await page.keyboard.press('Escape');
  },{script:true,trusted:null,operatorListen:'127.0.0.1:0'});
});
