import {test, expect} from '@playwright/test';
import {readFileSync,writeFileSync,readdirSync,mkdirSync} from 'node:fs';
import {DatabaseSync} from 'node:sqlite';
import {execFileSync} from 'node:child_process';
import {resolve} from 'node:path';
import {withLocalModel} from './test-model.js';

test('SQLx preview in a trusted project reads only a local snapshot',async({page},info)=>{
  let calls=0;
  await withLocalModel(page,info,(_,reply)=>{calls++;reply.writeHead(500).end();},async({cwd,ready})=>{
    const file=resolve(cwd,'app demo.db');
    const db=new DatabaseSync(file);
    db.exec('CREATE TABLE data(id)');
    db.close();
    const before=readFileSync(file);
    mkdirSync(resolve(cwd,'migrations'));
    writeFileSync(resolve(cwd,'migrations','007_private_name.sql'),'DROP TABLE data;');
    await page.setViewportSize({width:390,height:780});
    await page.getByLabel('Меню',{exact:true}).click();
    await page.getByRole('button',{name:'Проверить обновления базы',exact:true}).click();
    const dialog=page.getByRole('dialog',{name:'Проект'});
    await expect(dialog).toContainText('исходная база не меняется');
    await dialog.getByLabel('Выбрать файл базы').click();
    await dialog.getByRole('button',{name:'app demo.db'}).click();
    await expect(dialog.getByLabel('Файл SQLite в проекте')).toHaveValue('app demo.db');
    await dialog.getByRole('button',{name:'Проверить',exact:true}).click();
    await expect(page.getByText(/Ожидают применения \(1\) — 7/)).toBeVisible();
    await ready();
    await expect(page.locator('body')).not.toContainText('private_name');
    await expect(page.locator('body')).not.toContainText('DROP TABLE');
    expect(await page.evaluate(()=>document.documentElement.scrollWidth)).toBe(390);
    expect(readFileSync(file).equals(before)).toBe(true);
    expect(calls).toBe(0);
    await page.keyboard.press('Escape');
  });
});

test('restore names only selected files and rechecks the approved preview',async({page},info)=>{
  const cmd="git restore -- tracked.txt 'a file.txt'";
  const tool={index:0,id:'restore',type:'function',function:{name:'bash',arguments:JSON.stringify({cmd})}};
  await withLocalModel(page,info,()=>tool,async({cwd,home,ready})=>{
    const env=Object.fromEntries(Object.entries(process.env).filter(([key])=>!key.toUpperCase().startsWith('GIT_')));
    Object.assign(env,{HOME:home,USERPROFILE:home,GIT_CONFIG_NOSYSTEM:'1'});
    const git=(...args)=>execFileSync('git',['-c','user.name=Test','-c','user.email=test@example.invalid',
      '-c','commit.gpgSign=false',...args],{cwd,env,windowsHide:true});
    git('init','-q');
    const files=['tracked.txt','a file.txt','other.txt'];
    for(const name of files)writeFileSync(resolve(cwd,name),'before');
    git('add','--',...files);
    git('commit','-qm','initial');
    writeFileSync(resolve(cwd,files[0]),'edited');
    writeFileSync(resolve(cwd,files[2]),'preserve');
    await page.setViewportSize({width:390,height:780});
    await page.getByLabel('Задача',{exact:true}).fill('Верни две правки из индекса');
    await page.getByLabel('Отправить',{exact:true}).click();
    const warning=page.locator('.warning');
    await expect(warning).toContainText('Путей затронуто 2',{timeout:15000});
    await expect(warning).toContainText(files[0]);
    await expect(warning).toContainText(files[1]);
    await expect(warning).not.toContainText(files[2]);
    await expect(page.locator('#prompt')).toBeFocused();
    await page.reload();
    await expect(warning).toContainText('Путей затронуто 2');
    await expect(warning.getByRole('alert')).toBeInViewport();
    await expect(page.locator('#prompt')).toBeFocused();
    writeFileSync(resolve(cwd,files[1]),'newest');
    await page.getByText('Продолжить (y)').click();
    await ready();
    await expect(page.locator('.decision')).toHaveText(['Разрешение записано в журнал.']);
    expect(files.map(name=>readFileSync(resolve(cwd,name),'utf8'))).toEqual(['edited','newest','preserve']);
  });
});

test('reject with a reason and keep approval disabled while typing',async({page},info)=>{
  const cmd=process.platform==='win32'?'Remove-Item -LiteralPath sample.txt -Force':'rm -f -- sample.txt';
  const tool={index:0,id:'reject',type:'function',function:{name:'bash',arguments:JSON.stringify({cmd})}};
  await withLocalModel(page,info,()=>tool,async ({cwd,home,ready})=>{
    const file=resolve(cwd,'sample.txt');
    writeFileSync(file,'alpha');
    await page.getByLabel('Задача',{exact:true}).fill('Удали sample.txt');
    await page.getByLabel('Отправить',{exact:true}).click();
    const note='Файл нужен для сравнения';
    await page.getByLabel('Причина отказа').fill(note);
    await expect(page.getByText('Продолжить (y)')).toBeDisabled();
    await page.getByLabel('Причина отказа').press('Enter');
    await expect(page.getByLabel('Причина отказа')).toHaveValue(note);
    await page.getByRole('button',{name:'Отмена (N)'}).click();
    await ready();
    await expect(page.locator('.decision')).toHaveText(['Отказ записан в журнал.']);
    await page.reload();
    await ready();
    await expect(page.locator('.decision')).toHaveText(['Отказ записан в журнал.']);
    await expect(page.locator('.accepted').filter({hasText:note})).toHaveCount(0);
    expect(readFileSync(file,'utf8')).toBe('alpha');
    const folder=resolve(home,'projects');
    const db=new DatabaseSync(resolve(folder,readdirSync(folder)[0],'journal.db'),{readOnly:true});
    try {
      const {response}=db.prepare("SELECT response FROM interrupts WHERE kind='approval'").get();
      expect(JSON.parse(response)).toEqual({approved:false,note});
    } finally {db.close();}
  });
});

test('an irreversible operation waits for explicit cancellation even after Enter in auto',async({page},info)=>{
  test.setTimeout(50000);
  const cmd=process.platform==='win32'?'Remove-Item -LiteralPath sample.txt -Force':'rm -f -- sample.txt';
  const tool={index:0,id:'preview',type:'function',function:{name:'bash',arguments:JSON.stringify({cmd})}};
  await withLocalModel(page,info,()=>tool,async ({cwd,ready})=>{
    const file=resolve(cwd,'sample.txt');
    writeFileSync(file,'alpha');
    await page.getByLabel('Задача',{exact:true}).fill('Удали sample.txt');
    await page.getByLabel('Отправить',{exact:true}).click();
    await expect(page.locator('.warning')).toContainText('Объём файлов 5 байт',{timeout:15000});
    await expect(page.locator('#prompt')).toBeFocused();
    await page.screenshot({path:info.outputPath('consequences.png')});
    await page.keyboard.press('Enter');
    await expect(page.locator('.warning')).toBeVisible();
    await page.getByRole('button',{name:'Отмена (N)'}).click();
    await expect(page.locator('.delta').last()).toContainText('Ответ принят');
    await ready();
    expect(readFileSync(file,'utf8')).toBe('alpha');
    await expect(page.locator('.warning')).toHaveCount(0);
  });
});
