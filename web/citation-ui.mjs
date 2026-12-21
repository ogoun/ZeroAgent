// Called only by scripts/citation_suite.py --ui, in an isolated project.
import {spawn} from 'node:child_process';
import {once} from 'node:events';
import {readFileSync,readdirSync,realpathSync} from 'node:fs';
import {join} from 'node:path';
import {createInterface} from 'node:readline';
import {chromium,expect} from '@playwright/test';

const {agent,task,root,executablePath}=JSON.parse(readFileSync(0,'utf8'));
if(!root || !process.env.ZA_HOME || realpathSync(process.cwd())!==join(realpathSync(root),'project')
    || realpathSync(process.env.ZA_HOME)!==join(realpathSync(root),'profile')
    || readdirSync(process.cwd()).length || readdirSync(process.env.ZA_HOME).join()!=='config.toml'){
  throw new Error('S1 UI needs a fresh disposable project and profile');
}
const server=spawn(agent,['ui'],{windowsHide:true,stdio:['ignore','pipe','ignore']});
const exit=once(server,'exit');
const lines=createInterface({input:server.stdout})[Symbol.asyncIterator]();
let browser,stage='startup';
const timer=setTimeout(()=>server.kill(),165000);
try {
  const url=(await lines.next()).value;
  const pin=(await lines.next()).value.match(/\d{8}/)[0];
  browser=await chromium.launch({executablePath:executablePath||undefined});
  const page=await browser.newPage({locale:'ru-RU',viewport:{width:1280,height:800}});
  const faults=[];
  page.on('pageerror',()=>faults.push(true));
  page.setDefaultTimeout(9000);
  const click=name=>page.getByRole('button',{name,exact:true}).click();
  const ready=async(timeout=9000)=>expect(page.locator('.badge')).toHaveText('Готов к работе',{timeout});
  const send=async text=>{
    await page.getByLabel('Задача',{exact:true}).fill(text);
    await click('Отправить');
  };
  stage='pair';
  await page.goto(url);
  await page.getByLabel('Одноразовый код').fill(pin);
  await click('Подключиться →');
  await ready();
  stage='read-only';
  const mode=page.getByLabel('Режим работы');
  await mode.selectOption('read-only');
  await expect(mode).toHaveValue('read-only');
  stage='trust';
  const menu=page.getByLabel('Меню',{exact:true});
  if(await menu.isVisible())await menu.click();
  await click('Доверие');
  await page.locator('.answer').filter({hasText:'Доверять'}).waitFor();
  await click('Да (y)');
  await ready();
  await expect(mode).toHaveValue('read-only');
  stage='search';
  const accepted=page.locator('.feed .accepted');
  const before=await accepted.count();
  await send(task);
  await expect(accepted).toHaveCount(before+1);
  await ready(135000);
  stage='answer';
  const reply=page.locator('.feed article.delta > div').last();
  await expect(reply).toBeVisible();
  const text=await reply.innerText();
  if(!text.trim() || faults.length)throw Error();
  stage='exit';
  await send('/exit');
  if((await exit)[0]!==0)throw Error();
  process.stdout.write(text);
} catch {
  process.stderr.write('S1 UI failed at '+stage);
  process.exitCode=1;
} finally {
  clearTimeout(timer);
  if(server.exitCode===null)server.kill();
  if(browser) await browser.close();
}
