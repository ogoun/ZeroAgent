import {test,expect} from '@playwright/test';
import {spawn} from 'node:child_process';
import {once} from 'node:events';
import {withLocalModel} from './test-model.js';
import {mkdirSync} from 'node:fs';
import {createInterface} from 'node:readline';

test('ordinary browser fixtures skip the external release lookup',async({page},info)=>{
  const checked=page.waitForResponse(r=>new URL(r.url()).pathname==='/api/upgrade'
    &&r.request().method()==='POST'&&r.request().postDataJSON().action==='check');
  await withLocalModel(page,info,()=>{},async()=>{
    expect(await (await checked).json()).toEqual({});
    await expect(page.locator('header .upgrade')).toBeHidden();
  },{trusted:null});
});

test('only the owner can request a release, a bad download preserves the task and draft', async({page},info)=>{
  test.setTimeout(60000);
  const cwd=info.outputPath('project');
  mkdirSync(cwd,{recursive:true});
  const env={...process.env, ZA_NO_UPDATE_CHECK:'1', ZA_HOME:info.outputPath('home'), ZA_OPERATOR_LISTEN:'off'};
  for(const key of ['ZA_MEMORY_TOKEN','ZAM_TOKEN','ZA_LANG'])delete env[key];
  const proc=spawn(process.env.BFG_TEST_BIN||'bfg',['ui'],{cwd,env,windowsHide:true});
  const done=once(proc,'exit');
  try{
    const out=createInterface({input:proc.stdout})[Symbol.asyncIterator]();
    const link=new URL((await out.next()).value);
    const code=(await out.next()).value.match(/\d{8}/)[0];
    await page.goto(link.href);
    const running=await page.locator('html').getAttribute('data-version');
    expect(running).toMatch(/^\d+\.\d+\.\d+$/);
    await expect(page.locator('.brand small')).toHaveText('v'+running);
    const denied=await page.evaluate(async()=> (await fetch('/api/upgrade',{method:'POST',body:'{"action":"check"}'})).status);
    expect(denied).toBe(401);
    const actions=[];
    let fault='invalid';
    await page.route('**/api/upgrade',async route=>{
      const {action}=route.request().postDataJSON();
      actions.push(action);
      if(action==='restore')return route.continue();
      if(action==='check')return route.fulfill({json:{version:'1.2.3'}});
      if(action==='prepare'&&fault==='late')return route.fulfill({json:{ready:true}});
      await route.fulfill({json:{ready:fault!=='invalid',error:fault==='invalid'?fault:'locked'}});
    });
    await page.getByLabel('One-time code').fill(code);
    await page.getByText('Connect →').click();
    const control=page.locator('header .upgrade');
    await expect(control).toBeVisible({timeout:15000});
    await expect(control).toHaveAccessibleName(/1\.2\.3/);
    await expect(page.locator('aside .brand small')).toHaveText('v'+running);
    await expect(page.locator('.badge')).toHaveText('Ready to work');
    const field=page.locator('footer textarea:visible').first();
    await field.fill('my unsent text');
    await page.setViewportSize({width:360,height:720});
    expect(await page.locator('header').evaluate(el=>el.scrollWidth<=el.clientWidth)).toBeTruthy();
    await control.click();
    await expect(page.getByText(/Could not verify the package/)).toBeVisible();
    await expect(field).toHaveValue('my unsent text');
    expect(actions).toContain('prepare');
    expect(actions).not.toContain('restart');
    fault='locked';
    await control.click();
    const warning=page.locator('.updateError');
    await expect(warning).toContainText('bfg.exe');
    await expect(warning).toContainText('resmon');
    expect(actions).not.toContain('restart');
    expect(await warning.evaluate(el=>el.scrollWidth<=el.clientWidth)).toBeTruthy();
    await warning.getByRole('button').click();
    await expect(warning).toHaveCount(0);
    fault='late';
    await control.click();
    await expect(warning).toContainText('bfg.exe');
    expect(actions.filter(a=>a==='restart')).toHaveLength(1);
    await expect(control).toBeEnabled();
    await expect(field).toBeEditable();
    await expect(field).toHaveValue('my unsent text');
    await expect(page.locator('.badge')).toHaveText('Ready to work');
  }finally{proc.kill();await done}
});

test('wait for the running task, allow cancellation, then use its latest draft', async({page},info)=>{
  test.setTimeout(60000);
  const control=page.locator('header .upgrade');
  const restarts=[];
  let response;
  await page.route('**/api/upgrade',async route=>{
    const op=route.request().postDataJSON();
    if(op.action==='restore')return route.continue();
    if(op.action==='restart'){
      restarts.push(JSON.parse(op.draft));
      return route.fulfill({json:{error:'changed'}});
    }
    await route.fulfill({json:{version:'1.2.3',ready:op.action==='prepare'}});
  });
  await withLocalModel(page,info,(_,res)=>{response=res},async({ready})=>{
    const draft=page.getByLabel('Задача',{exact:true});
    await draft.fill('Объясни что такое HTTP');
    await page.getByLabel('Отправить',{exact:true}).click();
    await expect.poll(()=>!!response,{timeout:15000}).toBe(true);
    await control.click();
    await expect(control).toHaveText('После задачи · отменить');
    await control.click();
    await expect(control).toContainText('1.2.3');
    await control.click();
    await expect(control).toHaveText('После задачи · отменить');
    await draft.fill('Сохранить до перезапуска');
    expect(restarts).toHaveLength(0);
    response.writeHead(200,{'Content-Type':'text/event-stream'});
    for(const [delta,finish_reason] of [[{role:'assistant',content:'Ответ до обновления'},null],[{},'stop']])
      response.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
    response.end('data: [DONE]\n\n');
    await ready();
    await expect.poll(()=>restarts.map(item=>item.draft)).toEqual(['Сохранить до перезапуска']);
    await expect(page.locator('.feed')).toContainText('Ответ до обновления');
    await expect(draft).toHaveValue('Сохранить до перезапуска');
    await expect(control).toBeEnabled();
  },{trusted:null});
});
