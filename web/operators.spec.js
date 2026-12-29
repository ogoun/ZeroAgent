import {test,expect} from '@playwright/test';
import {spawnSync} from 'node:child_process';
import {createServer} from 'node:net';
import {readFileSync,writeFileSync} from 'node:fs';
import {withLocalModel} from './test-model.js';

test('pair operator outside the chat, reconnect and revoke from settings',async({page},info)=>{
  test.setTimeout(80000);
  await page.setViewportSize({width:390,height:720});
  const calls=[],results=[];
  let exposed=false,agent='';
  await withLocalModel(page,info,(messages,res,tools)=>{
    const schema=tools?.find(t=>t.function.name==='operator_task')?.function.parameters;
    const data=JSON.stringify([messages,tools]);
    exposed ||= data.includes('bfg1.')||data.includes(agent)||data.includes('disabled-node')||data.includes('exit 7')||data.includes('recipes.toml');
    const last=messages.at(-1);
    if(last.role==='tool')results.push(String(last.content).includes('"ports"')?'ports':
      String(last.content).includes('queued')?'queued':
      String(last.content).includes('Operator access must be checked')?'changed':'unknown');
    else {
      calls.push(schema?.properties.node.description||[]);
      if(schema)return {index:0,id:'case'+calls.length,type:'function',function:{
        name:'operator_task',arguments:JSON.stringify(calls.length===1
          ? {node:'*',action:'recipe_once',recipe:'verify',tags:['office']}
          : {node:'lab',action:calls.length===4?'listeners_weekly':'listeners_once'})
      }};
    }
    res.writeHead(200,{'Content-Type':'text/event-stream'});
    for(const [delta,finish_reason] of [[{role:'assistant',content:'Ответ принят'},null],[{},'stop']])
      res.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
    res.end('data: [DONE]\n\n');
  },async({cwd,home,ready})=>{
    const button=(panel,name)=>panel.getByRole('button',{name,exact:true});
    const direct=(op,proof=true)=>page.evaluate(async({op,proof})=>(await fetch('/api/operators',{
      method:'POST',headers:proof?{'X-ZeroAgent':sessionStorage.getItem('zeroagent')}:{},
      body:JSON.stringify({id:0,op})
    })).status,{op,proof});
    expect(await direct({action:'list'},false)).toBe(401);
    expect(await page.evaluate(async()=>(await fetch('/api/operator-alerts',{method:'POST'})).status)).toBe(401);
    const warnings=page.getByRole('button',{name:'Предупреждения Оператора'});
    const alerts=()=>page.evaluate(async()=>(await fetch('/api/operator-alerts',{
      method:'POST',headers:{'X-ZeroAgent':sessionStorage.getItem('zeroagent')},body:'{}'
    })).json());
    expect(await alerts()).toEqual({});
    expect(await direct({action:'invite',name:'test'})).toBe(409);
    expect(await direct({action:'list',password:'invalid'})).toBe(400);
    expect(await direct({action:'baseline',name:'lab',binding:'test',id:1})).toBe(400);
    const menu=page.getByLabel('Меню',{exact:true});
    if(await menu.isVisible())await menu.click();
    await button(page,'Настройки').click();
    const settings=page.getByRole('dialog',{name:'Настройки',exact:true});
    await button(settings,'Узлы').click();
    const d=page.getByRole('dialog',{name:'Узлы',exact:true});
    const listen=d.getByLabel('Адрес и порт агента');
    await expect(d).toContainText(/Приём включён · 127\.0\.0\.1:\d+/);
    await button(d,'Остановить приём').click();
    await expect(button(d,'Отмена')).toBeFocused();
    await button(d,'Подтвердить').click();
    await expect(listen).toHaveValue('0.0.0.0:7744');
    // A one-host install can enable the listener on confirmation. The first
    // request must carry no login data, and no listener starts on Cancel.
    let starts=0,preview=null;
    await page.route('**/api/operator-preview',async route=>{
      preview=route.request().postDataJSON();
      await route.fulfill({json:{agent:'192.0.2.9:7744',fingerprint:'SHA256:'+'x'.repeat(43),known:false,proof:'preview'}});
    });
    page.on('request',req=>{if(req.url().endsWith('/api/operator-install'))starts++});
    await button(d,'Установить по SSH').click();
    const ssh=page.getByRole('dialog',{name:'Установка по SSH'});
    await ssh.getByLabel('IP узла или IP:порт').fill('192.0.2.5');
    await ssh.getByLabel('Логин').fill('tester');
    await ssh.getByLabel('Пароль',{exact:true}).fill(['test','only'].join('-'));
    await button(ssh,'Проверить параметры').click();
    await expect(button(ssh,'Доверять и установить')).toBeVisible();
    expect(preview).toEqual({id:preview.id,address:'192.0.2.5:22',listen:'0.0.0.0:7744',start:true});
    await expect(ssh).toContainText('192.0.2.9:7744');
    await expect(ssh).toContainText('запустит Оператор');
    await expect(ssh).toContainText('при загрузке узла');
    await expect(ssh).toContainText('системная служба с правами root');
    await expect(ssh).toContainText('linger');
    await expect(ssh).toContainText(/node-[a-f0-9]{8}/);
    await expect(ssh).not.toContainText('node-192-0-2-5');
    await expect(button(ssh,'Назад')).toBeFocused();
    expect(await ssh.evaluate(x=>x.scrollWidth<=x.clientWidth+1)).toBe(true);
    await page.keyboard.press('Escape');
    await expect(ssh).toHaveCount(0);
    await expect(listen).toBeEnabled();
    expect(starts).toBe(0);
    await page.unroute('**/api/operator-preview');
    await listen.fill('127.0.0.1:0');
    await button(d,'Включить приём').click();
    await expect(button(d,'Отмена')).toBeFocused();
    await button(d,'Подтвердить').click();
    const line=d.getByText(/Приём включён/);
    agent=(await line.textContent()).split(' · ')[1];
    expect(agent).toMatch(/^127\.0\.0\.1:\d+$/);
    await d.getByLabel('Имя нового узла').fill('bad name');
    await button(d,'Создать приглашение').click();
    await expect(d.getByRole('alert')).toContainText('латинские');
    await d.getByLabel('Имя нового узла').fill('lab');
    await button(d,'Создать приглашение').click();
    const download=page.waitForEvent('download');
    await button(d,'Скачать приглашение').click();
    const file=await download;
    const input=readFileSync(await file.path());
    await file.delete();
    expect(input.subarray(0,5).toString()).toBe('bfg1.');
    expect(await page.evaluate(()=>document.body.innerText.includes('bfg1.') ||
      JSON.stringify([localStorage,sessionStorage]).includes('bfg1.'))).toBe(false);
    expect(await d.evaluate(x=>x.scrollWidth<=x.clientWidth+1)).toBe(true);
    const command=(args,stdin,profile=info.outputPath('node'))=>spawnSync(process.env.BFG_TEST_BIN||'bfg',['operator',...args],{
      input:stdin,cwd,timeout:35000,windowsHide:true,env:{...process.env,ZA_HOME:profile}
    }).status;
    expect(command(['join','--agent',agent],input)).toBe(0);
    expect(command(['run','--once','--read-only'])).toBe(0);
    await button(d,'Готово').click();
    await expect(d).toContainText('На связи');
    await d.screenshot({path:info.outputPath('nodes.png')});
    const accept=async()=>{
      await expect(button(d,'Отмена')).toBeFocused();
      const saved=page.waitForResponse(r=>r.url().endsWith('/api/operators'));
      await button(d,'Подтвердить').click();
      expect((await saved).ok()).toBe(true);
    };
    await button(d,'Задания').click();
    await expect(d).toContainText('Заданий пока нет');
    await expect(d.getByLabel('Период · Слушающие TCP-порты')).toBeHidden();
    const optional=d.locator('summary').filter({hasText:'Действия без модели'});
    await optional.click();
    await expect(button(d,'Установить обновления безопасности')).toHaveCount(0);
    await d.getByLabel('Период · Слушающие TCP-порты').selectOption('weekly');
    await button(d,'Проверить порты').click();
    await accept();
    await expect(button(d,'Отменить расписание')).toBeVisible();
    expect(command(['run','--once','--allow-listeners'])).toBe(0);
    await button(d,'Обновить').click();
    await expect(d).toContainText('TCP ·');
    await expect(d).not.toContainText(/образец|образцом/);
    const report=await d.innerText();
    expect(report.includes(agent.split(':')[1])).toBe(true);
    expect(report.includes('127.0.0.1')).toBe(false);
    expect(await alerts()).toEqual({});
    await expect(warnings).toHaveCount(0);
    await button(d,'Отменить расписание').click();
    await accept();
    await button(d,'← Узлы').click();
    await button(d,'Дать доступ проекту').click();
    await accept();
    await expect(button(d,'Убрать доступ проекта')).toBeVisible();
    const catalog=info.outputPath('recipes.toml');
    writeFileSync(catalog,"[commands]\nverify='exit 7'\n",{mode:0o600});
    const tick=()=>command(['run','--once','--recipes',catalog]);
    expect(tick()).toBe(0);
    await button(d,'Метки').click();
    await d.getByLabel('Метки через запятую').fill('office, Web');
    await button(d,'Сохранить').click();
    await expect(d).toContainText('office · web');
    await button(d,'Групповое задание').click();
    await d.getByLabel('Все указанные метки').fill('office, web');
    await button(d,'Показать').click();
    await expect(d).toContainText('verify');
    await d.getByRole('combobox',{name:'Действие',exact:true}).selectOption('recipe_once');
    await d.getByLabel('Имя локального сценария').fill('verify');
    await button(d,'Проверить состав').click();
    await expect(button(d,'Отмена')).toBeFocused();
    expect(await d.evaluate(x=>x.scrollWidth<=x.clientWidth+1)).toBe(true);
    await button(d,'Подтвердить').click();
    await expect(d).toContainText('В очереди');
    expect(tick()).toBe(0);
    await button(d,'Результаты').click();
    await expect(d).toContainText('Ошибка');
    await d.locator('summary').filter({hasText:'lab'}).click();
    await expect(d).toContainText(/code.?: 7|Код завершения · 7/);
    await button(d,'← Узлы').click();
    await expect(button(d,'Задания')).toBeVisible();
    expect(command(['invite','disabled-node'],undefined,home)).toBe(0);
    const close=async()=>{
      await page.keyboard.press('Escape');
      await expect(d).toHaveCount(0);
      await page.keyboard.press('Escape');
      await expect(settings).toHaveCount(0);
    };
    const reopen=async()=>{
      if(await menu.isVisible())await menu.click();
      await button(page,'Настройки').click();
      await button(settings,'Узлы').click();
    };
    const ask=async n=>{
      await close();
      await page.getByLabel('Задача',{exact:true}).fill(n===1
        ? 'Запусти сценарий verify на всех узлах с меткой office один раз'
        : n===4?'Проверяй порты на lab еженедельно':'Проверь слушающие порты на lab один раз');
      await button(page,'Отправить').click();
      await expect.poll(()=>calls.length).toBe(n);
    };
    await ask(1);
    expect(calls[0]).toContain('Known names: lab');
    await expect(page.locator('#prompt')).toBeFocused();
    await expect(page.locator('.feed')).toContainText('Запустить локальный сценарий «verify» один раз');
    await expect(page.locator('.feed')).toContainText('метки [office]');
    await button(page,'Да (y)').click();
    await expect.poll(()=>results).toEqual(['queued']);
    await ready();
    expect(tick()).toBe(0);
    await reopen();
    await ask(2);
    await expect(button(page,'Нет (N)')).toHaveCount(0);
    await expect.poll(()=>{
      if(results.length<2)expect(tick()).toBe(0);
      return results;
    },{timeout:13000,intervals:[500,1000]}).toEqual(['queued','ports']);
    await ready();
    await reopen();
    await button(d,'Задания').click();
    await expect(button(d,'Отменить расписание')).toHaveCount(0);
    expect(await alerts()).toEqual({});
    await optional.click();
    await d.getByLabel('Период · Слушающие TCP-порты').selectOption('once');
    await button(d,'Проверить порты').click();
    await expect(button(d,'Отменить задание')).toBeVisible();
    await close();
    await page.getByLabel('Задача',{exact:true}).focus();
    const socket=createServer(s=>s.destroy());
    await new Promise((resolve,reject)=>socket.once('error',reject).listen(0,'127.0.0.1',resolve));
    try {
      expect(command(['run','--once','--allow-listeners'])).toBe(0);
      // A changed one-off result, even after an earlier weekly job, is history only.
      expect(await alerts()).toEqual({});
      await page.evaluate(()=>document.dispatchEvent(new Event('visibilitychange')));
      await expect(warnings).toHaveCount(0);
      await expect(page.getByLabel('Задача',{exact:true})).toBeFocused();
      await page.reload();
      await ready();
      expect(await alerts()).toEqual({});
      await expect(warnings).toHaveCount(0);
      await reopen();
      await button(d,'Задания').click();
      await expect(d).toContainText(String(socket.address().port));
      await expect(d).not.toContainText(/образец|образцом|Изменения TCP/);
      await expect(button(d,'Отменить расписание')).toHaveCount(0);
      await expect(button(d,'Отменить задание')).toHaveCount(0);
      await button(d,'В чат').click();
      await expect(d).toHaveCount(0);
      await expect(settings).toHaveCount(0);
      await expect(page.getByLabel('Задача',{exact:true})).toHaveValue('На узле lab ');
      await expect(page.getByLabel('Задача',{exact:true})).toBeFocused();
      expect(calls).toHaveLength(2);
      await page.getByLabel('Задача',{exact:true}).fill('');
    } finally {socket.close()}
    await reopen();
    await button(d,'Задания').click();
    await button(d,'← Узлы').click();
    await button(d,'Убрать доступ проекта').click();
    await accept();
    await expect(button(d,'Дать доступ проекту')).toBeVisible();
    // A follow-up in the isolated group chat must fail before model
    // inference on revocation. A fresh project chat has no Operator tool.
    await close();
    const send=async text=>{
      await page.getByLabel('Задача',{exact:true}).fill(text);
      await button(page,'Отправить').click();
    };
    await send('Повтори проверку');
    await expect(page.locator('.feed')).toContainText('Для группы дайте проекту доступ');
    await ready();
    expect(calls).toHaveLength(2);
    await send('/new');
    await expect(page.locator('.feed')).toContainText('Новый разговор');
    await ready();
    await reopen();
    await ask(3);
    await ready();
    expect(calls[2]).toEqual([]);
    expect(exposed).toBe(false);
    await reopen();
    await button(d,'Дать доступ проекту').click();
    await accept();
    await expect(button(d,'Убрать доступ проекта')).toBeVisible();
    await ask(4);
    await expect(page.locator('#prompt')).toBeFocused();
    expect(command(['revoke','lab'],undefined,home)).toBe(0);
    await button(page,'Да (y)').click();
    await expect.poll(()=>results).toEqual(['queued','ports','changed']);
    await ready();
    expect(exposed).toBe(false);
    await reopen();
    await expect(d).toContainText('disabled-node');
    await button(d,'Отозвать').click();
    await expect(button(d,'Отмена')).toBeFocused();
    await button(d,'Подтвердить').click();
    await expect(d).toContainText('Узлы · 0');
    expect(await alerts()).toEqual({});
    expect(command(['run','--once','--read-only'])).toBe(1);
    await button(d,'Остановить приём').click();
    await button(d,'Подтвердить').click();
    await expect(listen).toBeVisible();
    await page.keyboard.press('Escape');
    await expect(d).toHaveCount(0);
    await page.keyboard.press('Escape');
    await expect(settings).toHaveCount(0);
    if(await menu.isVisible())await menu.click();
    await button(page,'Узлы').click();
    await expect(listen).toBeVisible();
    await page.keyboard.press('Escape');
    await expect(d).toHaveCount(0);
  },{script:true,operatorListen:'127.0.0.1:0'});
});

test('paginate, find and revoke a node past the first page on mobile',async({page},info)=>{
  test.setTimeout(80000);
  await page.setViewportSize({width:390,height:720});
  await withLocalModel(page,info,()=>{},async()=>{
    const menu=page.getByLabel('Меню',{exact:true});
    if(await menu.isVisible())await menu.click();
    const first=page.waitForRequest(r=>r.url().endsWith('/api/operators'));
    await page.getByRole('button',{name:'Узлы',exact:true}).click();
    const {id}=(await first).postDataJSON();
    const d=page.getByRole('dialog',{name:'Узлы',exact:true});
    const button=name=>d.getByRole('button',{name,exact:true});
    await expect(button('Обновить')).toBeVisible();
    const sizes=await page.evaluate(async id=>{
      const rows=[];
      for(let n=1;n<=51;n++){
        const reply=await fetch('/api/operators',{
          method:'POST',headers:{'X-ZeroAgent':sessionStorage.getItem('zeroagent')},
          body:JSON.stringify({id,op:{action:'invite',name:'lab_'+String(n).padStart(3,'0')}})
        });
        if(!reply.ok)throw Error(String(reply.status));
        const data=await reply.json();
        if(data.error)throw Error(data.error);
        rows.push(data.nodes.length);
      }
      return rows;
    },id);
    expect(Math.max(...sizes)).toBe(50);
    await button('Обновить').click();
    await expect(d).toContainText('1–50 / 51');
    await expect(d).not.toContainText('lab_051');
    await button('Далее').click();
    await expect(d).toContainText('51–51 / 51');
    await expect(d).toContainText('lab_051');
    await button('Назад').click();
    await expect(d).toContainText('lab_001');
    const search=d.getByLabel('Поиск по имени узла');
    await search.fill('LAB_051');
    await search.press('Enter');
    await expect(d).toContainText('Узлы · 1');
    await expect(d).toContainText('lab_051');
    await expect(button('Отозвать')).toHaveCount(1);
    expect(await d.evaluate(x=>x.scrollWidth<=x.clientWidth+1)).toBe(true);
    await button('Отозвать').click();
    await button('Подтвердить').click();
    await expect(d).toContainText('Узлы · 0');
    await button('Сбросить').click();
    await expect(d).toContainText('Узлы · 50');
    await expect(button('Далее')).toHaveCount(0);
    await search.fill('lab');
    await page.keyboard.press('Escape');
    await expect(d).toHaveCount(0);
  },{script:true});
});

test('busy port stays visible and enrollment alone is not a startup confirmation',async({page},info)=>{
  const socket=createServer(s=>s.destroy());
  await new Promise((ok,fail)=>socket.once('error',fail).listen(0,'127.0.0.1',ok));
  const operatorListen='127.0.0.1:'+socket.address().port;
  try{
    await withLocalModel(page,info,()=>{},async()=>{
      const menu=page.getByLabel('Меню',{exact:true});
      if(await menu.isVisible())await menu.click();
      await page.getByRole('button',{name:'Узлы',exact:true}).click();
      const d=page.getByRole('dialog',{name:'Узлы',exact:true});
      await expect(d.getByRole('alert')).toContainText('Приём не запущен');
      const address=d.getByLabel('Адрес и порт агента');
      await expect(address).toHaveValue(operatorListen);
      await address.fill('127.0.0.1:0');
      await d.getByRole('button',{name:'Включить приём'}).click();
      await d.getByRole('button',{name:'Подтвердить'}).click();
      await expect(d).toContainText('Приём включён');
      await expect(d.getByRole('alert')).toBeEmpty();
      await page.route('**/api/operator-preview',route=>route.fulfill({json:{
        agent:route.request().postDataJSON().listen,fingerprint:'SHA256:'+'x'.repeat(43),known:true,proof:'preview'
      }}));
      for(const [running,autostart] of [[true,false],[false,true],[true,true]]){
        await page.route('**/api/operator-install',route=>{
          expect(route.request().postDataJSON().autostart).toBe(true);
          return route.fulfill({json:{running,autostart,linux:true}});
        },{times:1});
        await d.getByRole('button',{name:'Установить по SSH'}).click();
        const ssh=page.getByRole('dialog',{name:'Установка по SSH'});
        await ssh.getByLabel('IP узла или IP:порт').fill('127.0.0.1');
        await ssh.getByLabel('Логин').fill('tester');
        await ssh.getByLabel('Пароль',{exact:true}).fill(['test','only'].join('-'));
        await ssh.getByRole('button',{name:'Проверить параметры'}).click();
        await ssh.getByRole('button',{name:'Установить',exact:true}).click();
        const done=ssh.getByRole('button',{name:'Готово'});
        await expect(done).toBeFocused();
        if(running&&autostart){
          await expect(ssh).toContainText('узел на связи');
          await expect(ssh).toContainText('Автозапуск при загрузке включён');
          await expect(ssh).not.toContainText('operator run');
        }else{
          await expect(ssh).toContainText(autostart?'узел не ответил':'Автозапуск не подтверждён');
          await expect(ssh).toContainText('~/ZeroAgent-Operator/bfg operator autostart status');
          await expect(ssh).not.toContainText('узел на связи');
        }
        await done.click();
      }
      await page.keyboard.press('Escape');
      await expect(d).toHaveCount(0);
    },{script:true,operatorListen});
  }finally{socket.close()}
});

test('external node selects a live Relay and keeps the result after closing the installer',async({page},info)=>{
  await page.setViewportSize({width:390,height:720});
  await withLocalModel(page,info,()=>{throw Error('No chat expected')},async()=>{
    const button=(panel,name)=>panel.getByRole('button',{name,exact:true});
    const relays=[
      {alias:'legacy',id:'old',online:true,operators:false},
      {alias:'edge',id:'edge',online:true,operators:true}
    ];
    let installations=[],preview,submitted,release;
    const pending=new Promise(resolve=>{release=resolve});
    await page.route('**/api/operators',async route=>{
      const response=await route.fetch();
      const body=await response.json();
      await route.fulfill({response,json:{...body,relays,installations}});
    });
    await page.route('**/api/operator-preview',async route=>{
      preview=route.request().postDataJSON();
      await route.fulfill({json:{agent:'192.0.2.9:7744',fingerprint:'SHA256:'+'x'.repeat(43),known:false,proof:'preview'}});
    });
    await page.route('**/api/operator-install',async route=>{
      const request=route.request().postDataJSON();
      submitted=request.relay;
      installations=[{name:request.name,relay:true,pending:true}];
      await pending;
      const result={error:'HTTPS · test failure'};
      installations=[{name:request.name,relay:true,result}];
      await route.fulfill({json:result});
    });
    const menu=page.getByLabel('Меню',{exact:true});
    if(await menu.isVisible())await menu.click();
    await button(page,'Настройки').click();
    await button(page.getByRole('dialog',{name:'Настройки',exact:true}),'Узлы').click();
    const d=page.getByRole('dialog',{name:'Узлы',exact:true});
    await button(d,'Установить по SSH').click();
    const ssh=page.getByRole('dialog',{name:'Установка по SSH'});
    const via=ssh.getByLabel('Связь с агентом');
    await expect(via.locator('option[value=old]')).toHaveJSProperty('disabled',true);
    await via.selectOption('edge');
    const endpoint=ssh.getByLabel('Адрес Relay для узла');
    await endpoint.fill('http://relay.example.org');
    await button(ssh,'Проверить параметры').click();
    await expect(ssh).toContainText('Укажите HTTPS-адрес');
    expect(preview).toBeUndefined();
    await endpoint.fill('https://relay.example.org/');
    await ssh.getByLabel('IP узла или IP:порт').fill('192.0.2.5');
    await ssh.getByLabel('Логин').fill('tester');
    await ssh.getByLabel('Пароль',{exact:true}).fill(['test','only'].join('-'));
    await button(ssh,'Проверить параметры').click();
    await expect(ssh).toContainText('Relay · https://relay.example.org');
    await expect(ssh).not.toContainText('192.0.2.9:7744');
    expect(preview).toEqual({id:preview.id,address:'192.0.2.5:22',listen:'0.0.0.0:7744',start:true,relay:{id:'edge',origin:'https://relay.example.org'}});
    await button(ssh,'Доверять и установить').click();
    await expect.poll(()=>submitted).toEqual(preview.relay);
    await button(ssh,'Закрыть установку').click();
    await expect(d).toContainText('Установка выполняется');
    release();
    await expect(d.locator('summary[role=alert]')).toContainText('Relay · HTTPS · test failure');
    await page.keyboard.press('Escape');
    await expect(d).toHaveCount(0);
    await page.keyboard.press('Escape');
    await expect(page.locator('dialog[open]')).toHaveCount(0);
  });
});
