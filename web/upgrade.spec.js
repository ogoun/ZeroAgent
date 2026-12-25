import {test,expect} from '@playwright/test';
import {spawn} from 'node:child_process';
import {once} from 'node:events';
import {mkdirSync} from 'node:fs';
import {createInterface} from 'node:readline';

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
    const denied=await page.evaluate(async()=> (await fetch('/api/upgrade',{method:'POST',body:'{"action":"check"}'})).status);
    expect(denied).toBe(401);
    const actions=[];
    await page.route('**/api/upgrade',async route=>{
      const {action}=route.request().postDataJSON();
      actions.push(action);
      if(action==='restore')return route.continue();
      await route.fulfill({json:action==='check'?{version:'1.2.3'}:{error:'invalid'}});
    });
    await page.getByLabel('One-time code').fill(code);
    await page.getByText('Connect →').click();
    const control=page.locator('header .upgrade');
    await expect(control).toBeVisible({timeout:15000});
    await expect(control).toHaveAccessibleName(/1\.2\.3/);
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
    await expect(page.locator('.badge')).toHaveText('Ready to work');
  }finally{proc.kill();await done}
});
