import {test,expect} from '@playwright/test';
import {spawnSync} from 'node:child_process';
import {join} from 'node:path';
import {mkdirSync,readFileSync,writeFileSync,existsSync} from 'node:fs';
import {withLocalModel} from './test-model.js';

test('new project remembers its parent and sets up the selected room',async({page},info)=>{
  await withLocalModel(page,info,()=>{},async({cwd,home,ready})=>{
    const listing=spawnSync(process.env.BFG_TEST_BIN||'bfg',['ui','--list'],{
      cwd,env:{...process.env,ZA_HOME:home},encoding:'utf8',windowsHide:true,timeout:10000
    });
    expect(listing.status).toBe(0);
    expect(listing.stdout).toContain(cwd);
    expect(listing.stdout).toContain(new URL(page.url()).port);
    const parent=info.outputPath('my projects');
    mkdirSync(parent,{recursive:true});
    const btn=name=>page.getByRole('button',{name,exact:true});
    const d=page.getByRole('dialog',{name:'Новый проект'});
    await btn('Новый проект').click();
    await d.getByLabel('Название проекта').fill('Проект 2');
    await d.getByLabel('Каталог для новых проектов').fill(parent);
    await d.getByLabel('Режим работы').selectOption('read-only');
    await d.getByLabel('Создать README.md').check();
    await expect(d.getByLabel('Подключить ZeroAIMemory')).not.toBeChecked();
    await expect(d.locator('output')).toHaveText(join(parent,'Проект 2'));
    await btn('Создать проект').click();
    await btn('Да (y)').click();
    await ready();
    expect(existsSync(join(parent,'Проект 2','README.md'))).toBe(true);
    await expect(page.getByLabel('Режим работы')).toHaveValue('read-only');
    await btn('Новый проект').click();
    await expect(d.getByLabel('Каталог для новых проектов')).toHaveValue(parent);
    await page.keyboard.press('Escape');
    await expect(d).not.toBeVisible();
    await page.getByLabel('Задача',{exact:true}).fill('/exit');
    await btn('Отправить').click();
    await expect(page.locator('.path strong')).toHaveText('workspace');
    await ready();
  });
});

test('the preview downloads the exact original bytes including non-text data',async({page},info)=>{
  await withLocalModel(page,info,()=>{},async({cwd})=>{
    const bytes=Buffer.alloc(67123,0xba);
    bytes[10]=0;
    const name='Запись 1.bin';
    writeFileSync(join(cwd,name),bytes);
    await page.keyboard.press('Control+Shift+F');
    const view=page.getByRole('dialog',{name:'Проект',exact:true});
    await view.locator('.fx-list').getByRole('button',{name,exact:true}).click();
    const pending=page.waitForEvent('download');
    await view.getByRole('button',{name:'Скачать файл'}).click();
    const download=await pending;
    expect(download.suggestedFilename()).toBe(name);
    expect(readFileSync(await download.path()).equals(bytes)).toBe(true);
    await view.getByRole('button',{name:'Закрыть окно (Esc)'}).click();
    await expect(view).not.toBeVisible();
  });
});
