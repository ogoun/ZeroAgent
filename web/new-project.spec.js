import {test,expect} from '@playwright/test';
import {spawnSync} from 'node:child_process';
import {join} from 'node:path';
import {mkdirSync,readFileSync,writeFileSync,existsSync} from 'node:fs';
import {assertPinnedClose,withLocalModel} from './test-model.js';

test('the project form keeps each option beside its caption at every width',async({page},info)=>{
  await page.setViewportSize({width:1280,height:840});
  await withLocalModel(page,info,()=>{},async({ready})=>{
    for(const lang of ['ru','en']){
      if(lang==='en'){
        await page.evaluate(()=>{document.cookie='bfg_appearance_v1=en.dark; Path=/; SameSite=Strict'});
        await page.reload();
      }
      await page.locator('aside [title="/project draft"]').click();
      const dialog=page.locator('dialog.new-project[open]');
      await expect(dialog.locator('input[type=checkbox]')).toHaveCount(3);
      await dialog.locator('[name=parent]').fill('/projects/'+'a'.repeat(96));
      await expect(dialog.locator('output')).toBeHidden();
      await dialog.locator('[name=name]').fill('Example');
      await dialog.locator('[name=memory]').check();
      await expect(dialog.locator('small')).toBeVisible();
      for(const [width,height] of [[320,568],[344,660],[507,697],[667,375],[712,660],[768,1024],[1440,900]]){
        await page.setViewportSize({width,height});
        expect(await dialog.evaluate(d=>{
          const issues=[];
          for(const el of [d,d.querySelector('form'),...d.querySelectorAll('label,button,output,small')]){
            if(el.scrollWidth>el.clientWidth+1)issues.push(el.tagName);
          }
          for(const box of d.querySelectorAll('input[type=checkbox]')){
            const label=box.closest('label');
            const row=label.getBoundingClientRect();
            const icon=box.getBoundingClientRect();
            const range=document.createRange();
            range.selectNodeContents(label.lastChild);
            const text=range.getBoundingClientRect();
            if(icon.width<16||icon.width>24||Math.abs(icon.height-icon.width)>1||
              icon.left-row.left>2||text.left-icon.right>14||text.left<icon.right||
              row.height<38||text.right>row.right+1||Math.abs(text.top+text.bottom-icon.top-icon.bottom)>5)
              issues.push(box.name);
          }
          return issues;
        }),lang+' '+width).toEqual([]);
        await assertPinnedClose(dialog,{requireScroll:height===375});
        const submit=dialog.locator('button.primary');
        await submit.scrollIntoViewIfNeeded();
        await expect(submit).toBeInViewport({ratio:0.99});
      }
      await page.keyboard.press('Escape');
      await expect(dialog).toHaveCount(0);
    }
    await page.evaluate(()=>{document.cookie='bfg_appearance_v1=ru.system; Path=/; SameSite=Strict'});
    await page.reload();
    await ready();
  });
});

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
