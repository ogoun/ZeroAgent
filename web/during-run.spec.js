import {test,expect} from '@playwright/test';
import {spawn,spawnSync} from 'node:child_process';
import {randomBytes} from 'node:crypto';
import {createServer} from 'node:net';
import {readFileSync,writeFileSync} from 'node:fs';
import {once} from 'node:events';
import {assertPinnedClose,withLocalModel} from './test-model.js';

const button=(root,name)=>root.getByRole('button',{name,exact:true});
const draft=page=>page.getByLabel('Задача',{exact:true});
const menu=async(page,name)=>{
  const toggle=button(page,'Меню');
  if(await toggle.isVisible())await toggle.click();
  if(name==='Все команды')await page.locator('aside .help').click();
  else await button(page.locator('aside'),name).click();
};
async function closeDialog(page){
  await page.keyboard.press('Escape');
  await expect(page.locator('dialog[open]')).toHaveCount(0);
}
function api(page,route,body){
  return page.evaluate(async({route,body})=>{
    const r=await fetch('/api/'+route,{method:'POST',headers:{'X-ZeroAgent':sessionStorage.getItem('zeroagent')},body:JSON.stringify(body)});
    return {status:r.status,data:r.ok?await r.json():null};
  },{route,body});
}
function finish(res){
  res.writeHead(200,{'Content-Type':'text/event-stream'});
  for(const [delta,finish_reason] of [[{role:'assistant',content:'готово'},null],[{},'stop']])
    res.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
  res.end('data: [DONE]\n\n');
}
async function start(page){
  await draft(page).fill('Объясни что такое HTTP');
  await button(page,'Отправить').click();
  await expect(page.locator('.badge')).toHaveText('В работе');
  await draft(page).fill('оставить черновик');
}
test('view settings, project memory and the actual operator directory while a task streams',async({page},info)=>{
  test.setTimeout(80000);
  await page.setViewportSize({width:1440,height:950});
  const requests=[],failures=[];
  page.on('pageerror',e=>failures.push(e.message));
  await withLocalModel(page,info,(_,res)=>{requests.push(res)},async({cwd,ready})=>{
    const d=page.locator('dialog[open]');
    const directory=()=>page.waitForRequest(r=>r.url().endsWith('/api/operators'));
    const req=directory();
    await menu(page,'Узлы');
    const {id}= (await req).postDataJSON();
    await expect(d).toContainText('Приём включён');
    const addr=(await d.getByText(/Приём включён/).textContent()).split(' · ')[1];
    await closeDialog(page);
    const {data}=await api(page,'operators',{id,op:{action:'invite',name:'testbox'}});
    const node=(args,input)=>spawnSync(process.env.BFG_TEST_BIN||'bfg',['operator',...args],{
      input,cwd,timeout:25000,windowsHide:true,env:{...process.env,ZA_HOME:info.outputPath('node')}
    }).status;
    expect(node(['join','--agent',addr],data.invitation)).toBe(0);
    expect(node(['run','--once','--read-only'])).toBe(0);
    await start(page);
    await expect.poll(()=>requests.length,{timeout:15000}).toBe(1);
    await expect(page.locator('aside [title="/new"]')).toBeDisabled();
    await expect(page.locator('aside [title="/memory session"]')).toBeEnabled();
    await menu(page,'Настройки');
    await expect(d).toContainText('доступны для просмотра');
    await expect(button(d,'Применить')).toBeHidden();
    await expect(d.locator('details input, details select')).toHaveCount(0);
    await expect(button(d,'Отозвать доверие')).toHaveCount(0);
    await closeDialog(page);
    await page.locator('aside [title="/memory project"]').click();
    await expect(d).toContainText('доступны для просмотра');
    await closeDialog(page);
    await menu(page,'Все проекты');
    await expect(page.locator('.catalog section')).toContainText('В работе');
    await expect(d).toHaveCount(0);
    for(const name of ['Лента событий','Модель','Все команды','Навыки','Календарь','Планировщик','Очередь памяти','План и проверки','Состав контекста','Ход работы']){
      await menu(page,name);
      await expect(d).toBeVisible();
      await expect(d).not.toContainText('Читаем журнал…');
      await expect(d).not.toContainText('Не удалось');
      await closeDialog(page);
    }
    await menu(page,'Ресурсы');
    const fromResources=directory();
    await button(d,'Подключиться к узлам · Оператор').click();
    const active=(await fromResources).postDataJSON().id;
    expect(active).not.toBe(id);
    await expect(d.locator('.node-title')).toContainText('testbox');
    await expect(button(d,'Добавить узел')).toHaveCount(0);
    await expect(button(d,'Отозвать')).toHaveCount(0);
    expect((await api(page,'operators',{id:active,op:{action:'invite',name:'blocked'}})).status).toBe(409);
    expect((await api(page,'operators',{id,op:{action:'list'}})).status).toBe(409);
    expect((await api(page,'settings',{id:active,values:{},remember:false})).status).toBe(409);
    await button(d,'Задания').click();
    await expect(d).toContainText('Заданий пока нет');
    await expect(button(d,'В чат')).toHaveCount(0);
    await closeDialog(page);
    await expect(draft(page)).toHaveValue('оставить черновик');
    expect(failures).toEqual([]);
    finish(requests[0]);
    await ready();
    expect(requests.length).toBe(1);
  },{operatorListen:'127.0.0.1:0'});
});

async function startRelay(info,run,beforeStart){
  const sock=createServer();
  sock.listen(0,'127.0.0.1');
  await once(sock,'listening');
  const listen='127.0.0.1:'+sock.address().port;
  await new Promise(resolve=>sock.close(resolve));
  const origin='http://'+listen;
  const config=info.outputPath('relay.json');
  const key=randomBytes(32).toString('hex');
  if(beforeStart)await beforeStart({origin,key});
  writeFileSync(config,JSON.stringify({origin,listen,key}),{mode:0o600});
  const proc=spawn(process.env.BFG_TEST_BIN||'bfg',['relay','serve-ui','--config',config],{
    env:{...process.env,ZA_HOME:info.outputPath('relay-home')},windowsHide:true
  });
  let message='';
  proc.stderr.on('data',data=>message+=data);
  try{
    await expect.poll(async()=>{
      if(proc.exitCode!==null)throw Error('Relay exited '+proc.exitCode+' '+message);
      try{return (await fetch(origin+'/agents')).status}catch{return 0}
    }).toBe(200);
    await run({origin,key});
  }finally{if(proc.exitCode===null){proc.kill();await once(proc,'exit')}}
}

test('Relay explains a refused port and clears the warning after automatic reconnection',async({page},info)=>{
  test.setTimeout(60000);
  await withLocalModel(page,info,()=>{},async()=>{
    await menu(page,'Relay');
    const dialog=page.getByRole('dialog',{name:'Relay',exact:true});
    const card=dialog.locator('article').filter({hasText:'studio'});
    await startRelay(info,async()=>{
      await expect(card).toContainText('На связи',{timeout:15000});
      await expect(card).not.toContainText('отклонил соединение');
      await expect(card).not.toContainText('повторит подключение');
    },async({origin,key})=>{
      await button(dialog,'Добавить Relay').click();
      const form=page.getByRole('dialog',{name:'Добавить Relay',exact:true});
      await form.locator('[name=action]').selectOption('add');
      await form.locator('[name=alias]').fill('studio');
      await form.locator('[name=key]').fill(key);
      await form.locator('[name=url]').fill(origin);
      await button(form,'Подключить').click();
      await expect(card).toContainText('Сервер отклонил соединение',{timeout:15000});
      await expect(card).toContainText('повторит подключение автоматически');
      expect((await card.textContent()).includes(key)).toBe(false);
      // A missed UI refresh must not replace the connection diagnosis or stop polling.
      await page.route('**/api/relay',route=>route.fulfill({status:503}),{times:1});
      const notice=dialog.locator(':scope > [role=status]');
      await expect(notice).toContainText('Не удалось обновить Relay',{timeout:10000});
      await expect(notice).toBeEmpty({timeout:10000});
      await expect(card).toContainText('Сервер отклонил соединение');
    });
    await closeDialog(page);
  });
});

test('Relay code joins the active desktop, remembers the browser, and resets live access',async({page,browser},info)=>{
  test.setTimeout(80000);
  const responses=[];
  await withLocalModel(page,info,(_,res)=>{responses.push(res);if(responses.length>1)finish(res)},async({ready,cwd})=>{
    const bytes=randomBytes(6*1024*1024+57);
    writeFileSync(cwd+'/export.bin',bytes);
    await startRelay(info,async({origin,key})=>{
      await start(page);
      await expect.poll(()=>responses.length,{timeout:15000}).toBe(1);
      await menu(page,'Relay');
      const d=page.getByRole('dialog',{name:'Relay',exact:true});
      await button(d,'Добавить Relay').click();
      const f=page.getByRole('dialog',{name:'Добавить Relay',exact:true});
      await f.locator('[name=action]').selectOption('add');
      await f.locator('[name=alias]').fill('studio');
      await f.locator('[name=key]').fill(key);
      await f.locator('[name=url]').fill(origin);
      await button(f,'Подключить').click();
      await expect(f).toHaveCount(0);
      await expect(d).toContainText('На связи');
      await closeDialog(page);
      const mobile=await browser.newContext({locale:'ru-RU',viewport:{width:375,height:720},isMobile:true,hasTouch:true});
      try{
        const phone=await mobile.newPage();
        const errors=[];
        phone.on('pageerror',err=>errors.push(err.message));
        await phone.goto(origin);
        await expect(phone.locator('#agent')).toHaveValue('studio');
        await expect(phone.locator('body')).toHaveJSProperty('scrollWidth',375);
        await phone.locator('#device').fill('My browser');
        await button(phone,'Запросить код').click();
        const banner=page.locator('#relay-codes strong');
        await expect(banner).toBeVisible({timeout:8000});
        const pin=await banner.textContent();
        expect(/^\d{8}$/.test(pin)).toBe(true);
        const loginURL=origin+'/a/studio/login';
        const post={method:'POST',headers:{Origin:origin},body:JSON.stringify({name:'Other',code:pin})};
        expect((await fetch(loginURL,post)).status).toBe(401);
        expect((await fetch(loginURL,{...post,headers:{Origin:'https://example.invalid'}})).status).toBe(403);
        await phone.locator('#code').fill(pin);
        await button(phone,'Вход').click();
        await expect(phone.locator('.badge')).toHaveText('В работе');
        await expect(phone.locator('.feed')).toContainText('Объясни что такое HTTP');
        await expect(phone.locator('.tools.steering')).toBeVisible();
        for(const width of [344,712,820,1280]){
          await phone.setViewportSize({width,height:700});
          await expect.poll(()=>phone.evaluate(()=>document.documentElement.scrollWidth)).toBe(width);
          const row=phone.locator('.tools.steering > button');
          await expect(phone.locator('.tools.steering .mode button')).toBeInViewport({ratio:0.99});
          const mode=await phone.locator('.tools.steering select').boundingBox();
          expect(mode.width).toBeGreaterThanOrEqual(130);
          await expect(row).toHaveCount(2);
          const [first,second]=await row.evaluateAll(nodes=>nodes.map(el=>el.getBoundingClientRect().top));
          expect(Math.abs(first-second)).toBeLessThan(1);
          await phone.screenshot({path:info.outputPath('relay-'+width+'.png')});
        }
        await phone.setViewportSize({width:375,height:720});
        await menu(phone,'Настройки');
        const settings=phone.getByRole('dialog',{name:'Настройки',exact:true});
        await expect(settings.locator('details').first()).toBeVisible();
        await expect.poll(()=>settings.evaluate(d=>d.scrollWidth-d.clientWidth)).toBeLessThan(2);
        await assertPinnedClose(settings,{requireScroll:true});
        await expect(button(settings,'Закрыть настройки')).toBeInViewport({ratio:0.99});
        await button(settings,'Закрыть настройки').click();
        await expect(settings).toHaveCount(0);
        await phone.getByLabel('Меню',{exact:true}).click();
        await phone.locator('aside .learn-toggle').click();
        const training=phone.locator('dialog.tutorial');
        await training.locator('nav [data-guide="threads"]').click();
        await expect(training.locator('.lesson')).toContainText('На разных устройствах');
        await phone.keyboard.press('Escape');
        await training.locator('.learn-toggle').click();
        await phone.locator('.threads>button').click();
        await phone.locator('.threads section>button').click();
        await phone.locator('.thread-form input').fill('Mobile');
        await phone.locator('.thread-form .primary').click();
        await expect(phone.locator('.threads [aria-current]')).toContainText('Mobile');
        await expect(phone.locator('.badge')).toHaveText('Готов к работе');
        const help=phone.locator('.composer .mode button');
        await expect(help).toBeInViewport({ratio:0.99});
        const selector=await phone.locator('.composer .mode select').boundingBox();
        const hint=await help.boundingBox();
        expect(hint.x).toBeGreaterThanOrEqual(selector.x+selector.width);
        expect(Math.abs(hint.y-selector.y)).toBeLessThan(1);
        await expect(page.locator('.badge')).toHaveText('В работе');
        await phone.getByLabel('Меню',{exact:true}).click();
        await phone.locator('.threads .catalog-row button:first-child').filter({hasText:'Основной диалог'}).click();
        await expect(phone.locator('aside.open')).toHaveCount(0);
        await expect(phone.locator('.badge')).toHaveText('В работе');
        // Drop the HTTP acknowledgement after the desktop has journaled the
        // phone input. Retrying the identical request must share its receipt.
        const tickets=[];
        await phone.route('**/api/act',async route=>{
          const body=route.request().postDataJSON();
          if(body.kind!=='queue')return route.continue();
          tickets.push(body);
          if(tickets.length>1)return route.continue();
          const accepted=await route.fetch();
          expect(accepted.status()).toBe(202);
          await route.abort();
        });
        const message='Добавь один короткий пример';
        await draft(phone).fill(message);
        await button(phone,'В очередь').click();
        await expect(phone.getByText(/Подтверждение доставки/)).toBeVisible();
        await expect(draft(phone)).toHaveValue(message);
        await button(phone,'В очередь').click();
        await expect(draft(phone)).toHaveValue('');
        expect(tickets[0].delivery).toBeTruthy();
        expect(tickets[1]).toEqual(tickets[0]);
        await expect(page.locator('.feed').getByText(message,{exact:true})).toHaveCount(1);
        await phone.unroute('**/api/act');
        expect(await phone.evaluate(async body=>(await fetch('./api/act',{method:'POST',
          headers:{'X-ZeroAgent':document.documentElement.dataset.relay},
          body:JSON.stringify({...body,text:'Different text'})})).status,tickets[0])).toBe(409);
        await phone.keyboard.press('Control+Shift+F');
        const files=phone.getByRole('dialog',{name:'Проект',exact:true});
        await button(files.locator('.fx-list'),'export.bin').click();
        const response=phone.waitForResponse(r=>r.url().endsWith('/api/workspace')&&r.request().postDataJSON().action==='download');
        const download=phone.waitForEvent('download',{timeout:30000});
        await button(files,'Скачать файл').click();
        const returned=await response;
        expect(returned.status()).toBe(200);
        expect(await returned.finished()).toBeNull();
        const copy=await download;
        expect(copy.suggestedFilename()).toBe('export.bin');
        expect(readFileSync(await copy.path()).equals(bytes)).toBe(true);
        await button(files,'Закрыть окно (Esc)').click();
        await expect(draft(phone)).toHaveValue('');
        expect(await phone.evaluate(async()=>(await fetch('./api/events',{
          headers:{'X-ZeroAgent':'a'.repeat(17000)}
        })).status)).toBe(431);
        await expect(phone.locator('.badge')).toHaveText('В работе');
        await expect(banner).toHaveCount(0,{timeout:8000});
        expect(await phone.evaluate(async body=>(await fetch('./login',{method:'POST',body})).status,post.body)).toBe(401);
        expect(await phone.evaluate(async()=>(await fetch('./api/relay',{method:'POST',
          headers:{'X-ZeroAgent':document.documentElement.dataset.relay},body:'{"op":"status"}'})).status)).toBe(403);
        await phone.reload();
        await expect(phone.locator('.badge')).toHaveText('В работе');
        await phone.goto(origin);
        await phone.getByRole('link',{name:'Открыть studio →'}).click();
        await expect(phone.locator('.badge')).toHaveText('В работе');
        await menu(page,'Relay');
        await expect(d).toContainText('My browser');
        const denied=phone.waitForResponse(r=>r.url().endsWith('/api/events')&&r.status()===401);
        page.once('dialog',q=>q.accept());
        await button(d,'Сбросить сеанс').click();
        await denied;
        await expect(d).toContainText('Нужен код');
        page.once('dialog',q=>q.accept());
        await button(d,'Удалить').click();
        await expect(d).not.toContainText('My browser');
        page.once('dialog',q=>q.accept());
        await button(d,'Отключить').click();
        await expect.poll(async()=>await (await fetch(origin+'/agents')).json()).toEqual([]);
        expect(errors).toEqual([]);
        await closeDialog(page);
        await expect(draft(page)).toHaveValue('оставить черновик');
        await expect(page.locator('.badge')).toHaveText('В работе');
        finish(responses[0]);await ready();
        await expect(page.locator('.feed').getByText(message,{exact:true})).toHaveCount(1);
      }finally{await mobile.close()}
    });
  });
});

test('two agents behind one Relay keep separate grants, survive restart and reject cross-tab proofs',async({page,browser},info)=>{
  test.setTimeout(90000);
  const admin2=await page.context().newPage();
  const mobile=await browser.newContext({locale:'en-US',viewport:{width:390,height:780}});
  const tab=await mobile.newPage();
  const second=await mobile.newPage();
  try{
    await startRelay(info,async({origin,key})=>{
      const enroll=async(p,name)=>{
        const result=await api(p,'relay',{op:'add',url:origin,alias:name,key});
        expect(result.status).toBe(200);
        await expect.poll(async()=> (await (await fetch(origin+'/agents')).json()).some(v=>v.name===name)).toBe(true);
      };
      const pair=async(owner,remote,name)=>{
        await remote.goto(origin);
        await remote.locator('#agent').selectOption(name);
        await button(remote,'Request code').click();
        await expect.poll(async()=>(await api(owner,'relay',{op:'status'})).data.services[0].code).not.toBeNull();
        const pin=(await api(owner,'relay',{op:'status'})).data.services[0].code;
        await expect(button(remote,'Sign in')).toBeEnabled();
        await remote.locator('#code').fill(pin);
        await button(remote,'Sign in').click();
        await expect(remote.locator('.badge')).toHaveText('Ready to work');
      };
      await withLocalModel(page,info,()=>{},async()=>{
        await enroll(page,'desk');
        await pair(page,tab,'desk');
        await withLocalModel(admin2,info,()=>{},async()=>{
          await enroll(admin2,'office');
          await second.goto(origin);
          await expect(second.getByRole('link')).toHaveCount(1);
          await pair(admin2,second,'office');
          const proof=await tab.evaluate(()=>document.documentElement.dataset.relay);
          expect(await second.evaluate(async p=>(await fetch('./api/events',{headers:{'X-ZeroAgent':p}})).status,proof)).toBe(401);
          await second.goto(origin);
          await expect(second.getByRole('link')).toHaveCount(2);
          await second.getByRole('link',{name:'Open desk →'}).click();
          await expect(second.locator('.badge')).toHaveText('Ready to work');
        },{home:info.outputPath('admin-two'),cwd:info.outputPath('office')});
      });
      await expect.poll(async()=>await (await fetch(origin+'/agents')).json()).toEqual([]);
      await withLocalModel(page,info,()=>{},async()=>{
        await expect.poll(async()=> (await (await fetch(origin+'/agents')).json()).length).toBe(1);
        await tab.goto(origin);
        await tab.getByRole('link',{name:'Open desk →'}).click();
        await expect(tab.locator('.badge')).toHaveText('Ready to work');
        const id=(await api(page,'relay',{op:'status'})).data.services[0].id;
        expect((await api(page,'relay',{op:'reset',id})).status).toBe(200);
        await tab.goto(origin+'/a/desk/');
        await expect(tab.locator('#request')).toBeVisible();
        await expect(tab.getByRole('link')).toHaveCount(0);
        await expect(tab.locator('#agent')).toHaveValue('desk');
        await button(tab,'Request code').click();
        await expect(button(tab,'Sign in')).toBeEnabled();
        const code=(await api(page,'relay',{op:'status'})).data.services[0].code;
        expect(code).toMatch(/^\d{8}$/);
        const wrong=code==='00000000'?'11111111':'00000000';
        const tryLogin=pin=>tab.evaluate(async code=>(await fetch('/a/desk/login',{
          method:'POST',body:JSON.stringify({name:'Retry',code})
        })).status,pin);
        for(let i=0;i<5;i++)expect(await tryLogin(wrong)).toBe(401);
        expect((await api(page,'relay',{op:'status'})).data.services[0].code).toBeNull();
        expect(await tryLogin(code)).toBe(401);
      },{trusted:null});
    });
  }finally{await mobile.close()}
});
