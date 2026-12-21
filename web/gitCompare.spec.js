import {test, expect} from '@playwright/test';
import {writeFileSync,mkdirSync,readFileSync} from 'node:fs';
import {execFileSync} from 'node:child_process';
import {resolve} from 'node:path';
import {withLocalModel} from './test-model.js';

test('compare one visible Git revision with the working copy without touching the index or the draft',async({page},info)=>{
  test.setTimeout(80000);
  const cwd=info.outputPath('workspace');
  const folder='Вложено',file='[x].txt',path=folder+'/'+file;
  mkdirSync(resolve(cwd,folder),{recursive:true});
  const env=Object.fromEntries(Object.entries(process.env).filter(([k])=>!/^GIT_/i.test(k)));
  const git=(...args)=>execFileSync('git',['-c','user.name=Tester','-c','user.email=test@example.invalid',
    '-c','commit.gpgsign=false','-c','core.hooksPath='+info.outputPath('empty-hooks'),...args],
    {cwd,windowsHide:true,env:{...env,GIT_CONFIG_NOSYSTEM:'1',GIT_CONFIG_GLOBAL:process.platform==='win32'?'NUL':'/dev/null'}}).toString().trim();
  const put=(name,data)=>writeFileSync(resolve(cwd,name),data);
  const save=message=>{
    git('add','--all');git('commit','--quiet','-m',message);return git('rev-parse','HEAD');
  };
  git('init','--quiet');
  const hidden='old-value-never-in-a-response';
  put(path,'-----BEGIN '+'PRIVATE KEY-----\n'+hidden);
  put(folder+'/x.txt','unrelated-data');
  const secret=save('initial');
  put(path,'x'.repeat(65537));const big=save('large');
  put(path,Buffer.from([65,0,66]));const binary=save('binary');
  put(path,'Общее\nБыло <em>текст</em>\n');const old=save('older');
  put('other.txt','only another file');const unrelated=save('unrelated');
  put(path,'Общее\nИндекс\n');const current=save('recent');
  const working='Общее\nСтало\n';
  put(path,working);
  const index=()=>readFileSync(resolve(cwd,'.git/index'));
  const original=index(),responses=[];
  page.on('response',async res=>{
    if(res.url().endsWith('/api/workspace')&&res.request().postDataJSON().action==='git_compare')
      responses.push(await res.text());
  });
  await page.setViewportSize({width:390,height:780});
  await withLocalModel(page,info,()=>{throw Error('unexpected model request')},async()=>{
    const draft=page.getByLabel('Задача',{exact:true});
    await draft.fill('Сохранить эту строку');
    await page.keyboard.press('Control+Shift+f');
    const project=page.getByRole('dialog',{name:'Проект',exact:true});
    const choose=name=>project.locator('.fx-list').getByRole('button',{name,exact:true}).click();
    await choose(folder);
    await expect(project.locator('.fx-list').getByRole('button',{name:file,exact:true})).toContainText('Изменён');
    await choose(file);
    const diff=page.getByRole('dialog',{name:'Сравнение с Git',exact:true});
    await project.getByRole('button',{name:'Сравнить с Git',exact:true}).click();
    await expect(diff).toContainText('− Индекс');
    await expect(diff).toContainText('recent');
    await expect(diff.getByRole('button',{name:'Более новый коммит'})).toBeDisabled();
    await diff.getByRole('button',{name:'Более ранний коммит'}).click();
    await expect(diff).toContainText('− Было');
    await expect(diff).toContainText('older');
    await diff.getByRole('button',{name:'Более новый коммит'}).click();
    await expect(diff).toContainText('− Индекс');
    await page.keyboard.press('Escape');
    await expect(project.locator('.fx-history')).not.toBeVisible();
    await expect.poll(()=>responses.length).toBe(3);
    await project.getByRole('button',{name:'Коммиты Git'}).click();
    const open=hash=>project.getByRole('button',{name:'Сравнить с '+hash.slice(0,9),exact:true}).click();
    await expect(project.locator('.fx-history')).toContainText('older');
    expect(responses).toHaveLength(3);
    const get=page.waitForRequest(r=>r.url().endsWith('/api/workspace')&&r.postDataJSON().action==='git_compare');
    await open(old);
    const req=await get;
    await expect(diff).toContainText('− Было <em>текст</em>');
    await expect(diff).toContainText('+ Стало');
    await expect(diff.locator('em,input')).toHaveCount(0);
    await expect(diff.getByText('В редактор')).toHaveCount(0);
    expect(await diff.evaluate(el=>el.scrollWidth<=el.clientWidth)).toBe(true);
    await page.screenshot({path:info.outputPath('gitcmp390.png')});
    await page.keyboard.press('Escape');
    await expect(project.locator('.fx-history')).toBeVisible();
    await open(current);
    await expect(diff).toContainText('− Индекс');
    await page.keyboard.press('Escape');
    for(const id of [secret,big,binary]){
      await open(id);
      await expect(diff).toContainText('Нет доступной пары');
      await page.keyboard.press('Escape');
    }
    const query=async reference=>page.evaluate(async({body,url,headers})=>{
      const res=await fetch(url,{headers,method:'POST',body:JSON.stringify(body)});
      return res.text();
    },{body:{...req.postDataJSON(),reference},url:req.url(),headers:req.headers()});
    for(const id of [unrelated,'HEAD','-p',old.slice(0,9),old+':other.txt']){
      expect(await query(id)).not.toContain('"parts"');
    }
    git('config','filter.sample.clean','false');
    await open(old);
    await expect(diff).toContainText('Нет доступной пары');
    await page.keyboard.press('Escape');
    for(const secret of [hidden,'unrelated-data','only another file'])expect(responses.join('')).not.toContain(secret);
    await page.keyboard.press('Escape');
    await page.keyboard.press('Escape');
    await expect(draft).toHaveValue('Сохранить эту строку');
    expect(index().equals(original)).toBe(true);
    expect(readFileSync(resolve(cwd,path),'utf8')).toBe(working);
  });
});
