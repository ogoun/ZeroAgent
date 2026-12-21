import {test,expect} from '@playwright/test';
import {mkdirSync,writeFileSync} from 'node:fs';
import {join} from 'node:path';
import {withLocalModel} from './test-model.js';

test('skills picker searches beyond page one, changes only the draft and keeps MCP read only',async({page},info)=>{
  test.setTimeout(50000);
  const home=info.outputPath('profile'),cwd=info.outputPath('workspace');
  const marker='hidden-instructions';
  mkdirSync(home,{recursive:true});
  for(let i=0;i<42;i++){
    const name='verify-'+String(i).padStart(2,'0'),dir=join(home,'skills',name);
    mkdirSync(dir,{recursive:true});
    writeFileSync(join(dir,'SKILL.md'),'---\nname: '+name+'\ndescription: '+marker+'\n---\nPrivate instructions\n');
  }
  writeFileSync(join(home,'config.toml'),[
    '[[mcp]]','project = '+JSON.stringify(cwd),'alias = "local_review"','tool = "test"',
    'description = "'+marker+'"','program = '+JSON.stringify(join(home,'unused.exe')),
    'program_blake3 = "'+'a'.repeat(64)+'"','catalog_blake3 = "'+'b'.repeat(64)+'"','max_argument_bytes = 270',
  ].join('\n'));
  await page.setViewportSize({width:390,height:844});
  await withLocalModel(page,info,()=>{throw Error('unexpected model request')},async()=>{
    const draft=page.getByLabel('Задача',{exact:true});
    const d=page.getByRole('dialog',{name:'Навыки и MCP',exact:true});
    const filter=d.getByLabel('Поиск навыков и MCP');
    const before=await page.locator('.feed').innerText();
    await draft.fill('Проверь отчёт');
    const open=async()=>{
      await page.getByLabel('Меню',{exact:true}).click();
      await page.locator('nav button[title="/skills"]').click();
      await expect(filter).toBeFocused();
      await expect(d).toContainText('verify-00');
    };
    await open();
    await expect(d).toContainText('mcp_local_review');
    await expect(d.getByRole('button',{name:/mcp_local_review/})).toHaveCount(0);
    await expect(d).not.toContainText('verify-41');
    await expect(d).not.toContainText(marker);
    await expect(d).not.toContainText('unused.exe');
    await page.screenshot({path:info.outputPath('skills390.png')});
    await d.getByRole('button',{name:'Ещё',exact:true}).click();
    await expect(d).toContainText('verify-41');
    const response=page.waitForResponse(r=>r.url().endsWith('/api/settings')&&r.request().postDataJSON().filter==='VERIFY-41');
    await filter.fill('VERIFY-41');
    const raw=await (await response).text();
    for(const text of [marker,'Private instructions',home,cwd,'verify-00'])expect(raw).not.toContain(text);
    await expect(d).toContainText('verify-41');
    await expect(d).not.toContainText('verify-00');
    expect(await d.evaluate(n=>n.scrollWidth<=n.clientWidth)).toBe(true);
    await filter.press('Enter');
    await expect(d).toHaveCount(0);
    await expect(draft).toHaveValue('/skill verify-41 Проверь отчёт');
    await expect(draft).toBeFocused();
    await open();
    await filter.press('ArrowDown');
    await page.keyboard.press('ArrowDown');
    await expect(d.getByRole('button',{name:/verify-01/})).toBeFocused();
    await page.keyboard.press('Enter');
    await expect(draft).toHaveValue('/skill verify-01 Проверь отчёт');
    await open();
    await filter.fill('unknown item');
    await expect(d).toContainText('Ничего не найдено');
    await page.keyboard.press('Escape');
    await expect(d).toHaveCount(0);
    await expect(draft).toHaveValue('/skill verify-01 Проверь отчёт');
    await draft.fill('/goal другая команда');
    await open();
    await d.getByRole('button',{name:/verify-02/}).click();
    await expect(d).toContainText('Сохраните текущую команду');
    await page.keyboard.press('Escape');
    await expect(draft).toHaveValue('/goal другая команда');
    expect(await page.locator('.feed').innerText()).toBe(before);
  });
});
