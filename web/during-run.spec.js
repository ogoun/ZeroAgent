import {test,expect} from '@playwright/test';
import {spawnSync} from 'node:child_process';
import {withLocalModel} from './test-model.js';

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
    await menu(page,'Оператор');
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
    await expect(button(d,'Изменить')).toBeHidden();
    await closeDialog(page);
    await page.locator('aside [title="/memory project"]').click();
    await expect(d).toContainText('доступны для просмотра');
    await closeDialog(page);
    for(const name of ['Лента событий','Модель','Все команды','Навыки','Календарь','Планировщик','Все проекты','Очередь памяти','План и проверки','Состав контекста','Ход работы']){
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

test('one-use phone link joins the active desktop, cannot invite and loses live access on revoke',async({page,browser},info)=>{
  test.setTimeout(60000);
  const responses=[];
  await withLocalModel(page,info,(_,res)=>{responses.push(res)},async({ready})=>{
    await start(page);
    await expect.poll(()=>responses.length,{timeout:15000}).toBe(1);
    await menu(page,'Подключить телефон');
    const d=page.locator('dialog.device');
    await button(d,'Создать QR-код').click();
    await expect(d.locator('canvas')).toBeVisible();
    const url=await d.locator('code').textContent();
    expect(/^http:\/\/127\.0\.0\.1:\d+\/#phone-[a-f0-9]{64}$/.test(url)).toBe(true);
    // Optional optical check in CI. Decode the displayed image in memory, never log the invitation.
    if(process.env.BFG_TEST_QR_PYTHON){
      const pixels=await d.locator('canvas').screenshot();
      const scan=spawnSync(process.env.BFG_TEST_QR_PYTHON,['-B','-c',
        'import cv2,numpy as np,sys; im=cv2.imdecode(np.frombuffer(sys.stdin.buffer.read(),dtype=np.uint8),0); print(cv2.QRCodeDetector().detectAndDecode(im)[0])'
      ],{input:pixels,timeout:15000,windowsHide:true});
      expect(scan.status).toBe(0);
      expect(scan.stdout.toString().trim()===url).toBe(true);
    }
    const pin=await d.locator('strong').last().textContent();
    expect(/^\d{8}$/.test(pin)).toBe(true);
    const mobile=await browser.newContext({viewport:{width:375,height:720}});
    try{
      const phone=await mobile.newPage();
      await phone.addInitScript(()=>localStorage.setItem('zero.appearance.v1',JSON.stringify({language:'ru'})));
      await phone.goto(url);
      await phone.getByLabel('Одноразовый код').fill(pin);
      await button(phone,'Подключиться →').click();
      await expect(phone.locator('.badge')).toHaveText('В работе');
      await expect(phone.locator('.feed')).toContainText('Объясни что такое HTTP');
      await expect(draft(phone)).toHaveValue('');
      await expect(d).toContainText('Телефон на связи');
      await expect(d.locator('canvas')).toHaveCount(0);
      expect((await api(phone,'device','invite')).status).toBe(403);
      await phone.reload();
      await expect(phone.locator('.badge')).toHaveText('В работе');
      const denied=phone.waitForResponse(r=>r.url().endsWith('/api/events')&&r.status()===401);
      await button(d,'Отключить телефон').click();
      await denied;
      expect((await api(phone,'device','status')).status).toBe(401);
      await closeDialog(page);
      await expect(draft(page)).toHaveValue('оставить черновик');
      await expect(page.locator('.badge')).toHaveText('В работе');
      finish(responses[0]);
      await ready();
    }finally{await mobile.close()}
  });
});
