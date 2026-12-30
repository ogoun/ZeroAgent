import {test, expect, chromium} from '@playwright/test';
import {spawn} from 'node:child_process';
import {once} from 'node:events';
import {createInterface} from 'node:readline';
import {mkdirSync,realpathSync} from 'node:fs';

test('reopen a closed tab and keep appearance across new ports and restarts',async({page,context,browser},info)=>{
  test.setTimeout(80000);
  const servers = [];
  async function launch(name,port) {
    const cwd=info.outputPath(name);
    mkdirSync(cwd,{recursive:true});
    const env={...process.env,ZA_HOME:info.outputPath(name+'-home'),ZA_OPERATOR_LISTEN:'off',LLAMA_URL:'http://127.0.0.1:1'};
    for(const key of ['ZA_MEMORY_TOKEN','ZAM_TOKEN','ZA_LANG']) delete env[key];
    const args=port ? ['ui','--port',port] : ['ui'];
    const proc=spawn(process.env.BFG_TEST_BIN || 'bfg',args,{cwd,env,windowsHide:true});
    let consoleText='';
    proc.stderr.on('data',data=>{consoleText+=data});
    const exit=once(proc,'exit');
    const stop=async()=>{if(proc.exitCode===null && !proc.killed)proc.kill();await exit;};
    servers.push(stop);
    const out=createInterface({input:proc.stdout})[Symbol.asyncIterator]();
    const link=new URL((await out.next()).value);
    const code=(await out.next()).value.match(/\d{8}/)[0];
    await expect.poll(()=>consoleText).toContain('ZeroAgent  ·  '+realpathSync.native(cwd));
    return {link,code,stop};
  }
  const ready=tab=>expect(tab.locator('.badge')).toHaveText('Готов к работе');
  const darkRussian=async tab=>{
    await expect(tab.locator('html')).toHaveAttribute('lang','ru');
    await expect(tab.locator('html')).toHaveAttribute('data-theme','dark');
  };
  try {
    const first=await launch('first');
    await page.goto(first.link.href);
    await page.locator('zero-appearance button:visible').first().click();
    const dialog=page.locator('dialog.zero-appearance');
    await dialog.getByLabel('Theme').selectOption('dark');
    await dialog.getByLabel('Language / Язык').selectOption('ru');
    await dialog.getByRole('button',{name:'Apply'}).click();
    await darkRussian(page);
    await page.getByLabel('Одноразовый код').fill(first.code);
    await page.getByText('Подключиться →').click();
    await ready(page);
    await page.getByLabel('Задача',{exact:true}).fill('/progress');
    await page.getByLabel('Отправить',{exact:true}).click();
    await expect(page.locator('.accepted').last()).toHaveText('/progress');
    await ready(page);
    expect(await page.evaluate(()=>!JSON.stringify(localStorage).includes(sessionStorage.getItem('zeroagent')))).toBe(true);
    await page.close();

    const guest=await browser.newContext();
    try {
      const stranger=await guest.newPage();
      await stranger.goto(first.link.href);
      await expect(stranger.getByRole('heading',{name:'Sign in to project'})).toBeVisible();
      await expect(stranger.locator('#pin,.feed')).toHaveCount(0);
    } finally {await guest.close();}

    for(const url of [first.link.href, first.link.origin]){
      const tab=await context.newPage();
      let pairs=0;
      tab.on('request',req=>{if(req.url().endsWith('/api/pair'))pairs++;});
      await tab.goto(url);
      await ready(tab);
      await darkRussian(tab);
      await expect(tab.locator('.accepted').last()).toHaveText('/progress');
      expect(pairs).toBe(0);
      expect(new URL(tab.url()).hash.length).toBe(0);
      if(url===first.link.origin){
        // Changing tabs must neither answer nor discard a pending confirmation.
        await tab.getByRole('button',{name:'Доверие',exact:true}).click();
        await expect(tab.locator('.answer')).toContainText('[y/N]');
        const replacement=await context.newPage();
        await replacement.goto(url);
        await expect(replacement.locator('.answer')).toContainText('[y/N]');
        await expect(tab.locator('.answer')).toContainText('[y/N]');
        await tab.close();
        await expect(replacement.locator('.answer')).toContainText('[y/N]');
        await replacement.getByRole('button',{name:'Нет (N)',exact:true}).click();
        await ready(replacement);
        await replacement.close();
      }else await tab.close();
    }

    const other=await launch('other');
    expect(other.link.port).not.toBe(first.link.port);
    const second=await context.newPage();
    await second.emulateMedia({colorScheme:'light'});
    await second.goto(other.link.href);
    await darkRussian(second);
    await expect(second.getByLabel('Одноразовый код')).toBeVisible();
    await first.stop();
    const restarted=await launch('first',first.link.port);
    await second.goto(restarted.link.href);
    await darkRussian(second);
    await expect(second.locator('.feed')).toHaveCount(0);
    await second.getByLabel('Одноразовый код').fill(restarted.code);
    await second.getByText('Подключиться →').click();
    await ready(second);
  } finally {await Promise.all(servers.map(stop=>stop()));}
});

test('a browser restart can restore the running UI but cookie removal ends access',async({},info)=>{
  const cwd=info.outputPath('workspace');
  mkdirSync(cwd,{recursive:true});
  const env={...process.env,ZA_HOME:info.outputPath('home'),ZA_OPERATOR_LISTEN:'off',LLAMA_URL:'http://127.0.0.1:1'};
  for(const key of ['ZA_MEMORY_TOKEN','ZAM_TOKEN','ZA_LANG']) delete env[key];
  const proc=spawn(process.env.BFG_TEST_BIN || 'bfg',['ui'],{cwd,env,windowsHide:true});
  const exit=once(proc,'exit');
  const out=createInterface({input:proc.stdout})[Symbol.asyncIterator]();
  const launch=()=>chromium.launchPersistentContext(info.outputPath('browser'),{
    executablePath:process.env.BFG_TEST_CHROMIUM,headless:true,args:['--disable-gpu']
  });
  let context;
  try {
    const url=new URL((await out.next()).value);
    const code=(await out.next()).value.match(/\d{8}/)[0];
    context=await launch();
    const first=await context.newPage();
    await first.goto(url.href);
    await first.getByLabel('One-time code').fill(code);
    await first.getByText('Connect →').click();
    await expect(first.locator('.badge')).toHaveText('Ready to work');
    const composer=first.locator('.composer textarea');
    await composer.fill('Draft kept in the original browser');
    await composer.press('Control+s');
    await composer.fill('Continue after restart');
    await context.close();
    context=await launch();
    const next=await context.newPage();
    await next.goto(url.origin);
    await expect(next.locator('.badge')).toHaveText('Ready to work');
    await expect(next.locator('.composer textarea')).toHaveValue('Continue after restart');
    await expect(next.locator('.drafts')).toContainText('Draft kept in the original browser');
    await next.close();
    await context.clearCookies();
    const unpaired=await context.newPage();
    await unpaired.goto(url.href);
    await expect(unpaired.getByRole('heading',{name:'Sign in to project'})).toBeVisible();
    await expect(unpaired.locator('#pin,.feed,.drafts,.composer textarea')).toHaveCount(0);
  } finally {
    if(proc.exitCode===null)proc.kill();
    await exit;
    await context?.close();
  }
});

test('English is the default, manual themes persist, locale changes preserve access', async ({page},info) => {
  const cwd = info.outputPath('workspace');
  mkdirSync(cwd,{recursive:true});
  const env = {...process.env,ZA_HOME:info.outputPath('home'),ZA_OPERATOR_LISTEN:'off',LLAMA_URL:'http://127.0.0.1:1'};
  delete env.ZA_MEMORY_TOKEN;
  delete env.ZAM_TOKEN;
  delete env.ZA_LANG;
  const server = spawn(process.env.BFG_TEST_BIN || 'bfg',['ui'],{cwd,env,windowsHide:true});
  const exit = once(server,'exit');
  const lines = createInterface({input:server.stdout})[Symbol.asyncIterator]();
  const errors = [];
  page.on('pageerror', e => errors.push(e.name));
  const html = page.locator('html');
  const dialog = page.locator('dialog.zero-appearance');
  const open = async () => page.locator('zero-appearance button:visible').first().click();
  const screenshot = name => page.screenshot({path:info.outputPath(name+'.png'),animations:'disabled'});
  try {
    await page.emulateMedia({colorScheme:'dark'});
    await page.setViewportSize({width:375,height:720});
    await page.goto((await lines.next()).value);
    const codeLine = (await lines.next()).value;
    expect(/^Sign-in code  \d{8}$/.test(codeLine)).toBe(true);
    const pin = codeLine.match(/\d{8}/)[0];
    expect((await lines.next()).value).toContain('within 5 minutes');
    await expect(page.getByLabel('One-time code')).toBeVisible();
    await expect(html).toHaveAttribute('lang','en');
    await expect(html).toHaveAttribute('data-theme','dark');
    await page.emulateMedia({colorScheme:'light'});
    await expect(html).toHaveAttribute('data-theme','light');
    await open();
    await dialog.getByLabel('Theme').selectOption('dark');
    await expect(html).toHaveAttribute('data-theme','dark');
    await screenshot('preview');
    await page.keyboard.press('Escape');
    await expect(dialog).toHaveCount(0);
    await expect(html).toHaveAttribute('data-theme','light');
    await open();
    await dialog.getByLabel('Theme').selectOption('dark');
    await dialog.getByLabel('Language / Язык').selectOption('ru');
    await dialog.getByRole('button',{name:'Apply'}).click();
    await expect(page.getByLabel('Одноразовый код')).toBeVisible();
    await expect(html).toHaveAttribute('lang','ru');
    await expect(html).toHaveAttribute('data-theme','dark');
    expect(await page.evaluate(()=>location.hash.length)).toBe(0);
    await screenshot('login');
    await page.getByLabel('Одноразовый код').fill(pin);
    await page.getByText('Подключиться →').click();
    await page.setViewportSize({width:1280,height:840});
    await expect(page.getByLabel('Задача',{exact:true})).toBeVisible();
    const projectMemory=page.locator('button[title="/memory project"]');
    await expect(projectMemory).toHaveAccessibleName('Подключить ZeroAIMemory');
    await open();
    await dialog.getByLabel('Тема').selectOption('light');
    await dialog.getByLabel('Language / Язык').selectOption('en');
    await dialog.getByRole('button',{name:'Применить'}).click();
    await expect(page.getByLabel('Task',{exact:true})).toBeVisible();
    await page.reload();
    await expect(html).toHaveAttribute('lang','en');
    await expect(html).toHaveAttribute('data-theme','light');
    await expect(page.getByLabel('Task',{exact:true})).toBeVisible();
    await expect(projectMemory).toHaveAccessibleName('Connect ZeroAIMemory');
    await projectMemory.click();
    const memory=page.getByRole('dialog',{name:'Connect ZeroAIMemory'});
    await expect(memory.getByRole('button',{name:'Connect server'})).toBeVisible();
    await page.keyboard.press('Escape');
    await expect(memory).toHaveCount(0);
    await screenshot('work');
    await expect(page.locator('.info')).toContainText('Memory · disconnected');
    const copy = 'Задача Файлы Отмена';
    const input = page.getByLabel('Task',{exact:true});
    await input.fill(copy);
    await open();
    await dialog.getByLabel('Theme').selectOption('dark');
    await dialog.getByRole('button',{name:'Apply'}).click();
    await expect(input).toHaveValue(copy);
    await page.getByRole('button',{name:'Settings',exact:true}).click();
    await expect(page.locator('dialog:visible').last()).toContainText('Settings');
    await screenshot('settings');
    await expect(page.locator('dialog:visible').last()).toContainText('Memory server');
    await expect(page.locator('dialog:visible').last()).not.toContainText(/[а-яё]/i);
    await page.keyboard.press('Escape');
    await input.fill('/memory off');
    await input.press('Enter');
    await expect(page.getByText('Memory disabled for new tasks.', {exact:true})).toBeVisible();
    await input.fill('/file ../denied.txt');
    await input.press('Enter');
    await page.getByRole('button',{name:'Yes (y)',exact:true}).click();
    await expect(page.locator('.note').last()).toContainText('Cannot preview this file.');
    await input.fill('/schedule list');
    await input.press('Enter');
    await expect(page.locator('.note').last()).toContainText('No scheduled jobs.');
    expect(errors).toEqual([]);
  } finally {
    if (server.exitCode===null) server.kill();
    await exit;
  }
});
