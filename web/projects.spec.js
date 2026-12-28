import {test,expect} from '@playwright/test';
import {DatabaseSync} from 'node:sqlite';
import {mkdirSync,writeFileSync} from 'node:fs';
import {join} from 'node:path';
import {withLocalModel} from './test-model.js';

test('projects keep drafts private and use stable numbers for namesakes in general chat',async({page},info)=>{
  let requests=0;
  await page.setViewportSize({width:390,height:844});
  await withLocalModel(page,info,(_,response)=>{requests++;response.writeHead(500).end()},async({cwd,home,ready})=>{
    const db=new DatabaseSync(join(home,'projects.db'));
    try{
      db.exec('CREATE TABLE IF NOT EXISTS projects(id INTEGER PRIMARY KEY AUTOINCREMENT,path TEXT UNIQUE NOT NULL); CREATE TABLE IF NOT EXISTS project_names(project INTEGER PRIMARY KEY,label TEXT NOT NULL)');
      const add=db.prepare('INSERT INTO projects(id,path) VALUES(?,?)');
      expect(db.prepare('SELECT path FROM projects WHERE id=1').get().path).toBe(cwd);
      for(let n=2;n<17;n++){
        const path=info.outputPath('group'+n,'Проект');
        if(n!==4)mkdirSync(path,{recursive:true});
        add.run(n,path);
      }
      db.prepare('INSERT INTO project_names(project,label) VALUES(2,?)').run('Личный <b>проект</b>');
    }finally{db.close()}
    const field=page.getByLabel('Задача',{exact:true}), dialog=page.getByRole('dialog',{name:'Проекты',exact:true});
    const menu=async cmd=>{
      await page.getByLabel('Меню',{exact:true}).click();
      await page.locator('nav button[title="'+cmd+'"]').click();
    };
    await field.fill('/chat');
    await field.press('Enter');
    await expect(page.locator('.path strong')).toHaveText('Общий разговор');
    await ready();
    await field.fill('Что запланировано?');
    const before=await page.locator('.feed').innerText();
    await page.locator('header .path').click();
    await expect(dialog).toContainText('Личный <b>проект</b>');
    await expect(dialog.locator('b')).toHaveCount(0);
    await expect(dialog.getByRole('button',{name:'Спросить @4',exact:true})).toBeDisabled();
    await page.screenshot({path:info.outputPath('projects390.png')});
    const location=dialog.locator('article').nth(1).locator('details');
    await expect(location.locator('p')).not.toBeVisible();
    await expect(location.locator('summary')).toContainText('group2');
    await location.locator('summary').click();
    await expect(location.locator('p')).toHaveText(info.outputPath('group2','Проект'));
    await location.locator('summary').click();
    await dialog.getByRole('button',{name:'Сводка в вопрос'}).click();
    const draft=await field.inputValue();
    expect(draft).toContain('Что запланировано?');
    expect(draft).toContain('Личный <b>проект</b>');
    expect(draft).toContain('Папка недоступна');
    expect(draft).not.toContain('group2');
    expect(draft).not.toContain(cwd);
    expect(requests).toBe(0);
    await field.fill('Что запланировано?');
    await page.locator('header .path').click();
    await dialog.getByRole('button',{name:'Дальше'}).click();
    await dialog.getByRole('button',{name:'Спросить @16',exact:true}).click();
    await expect(dialog).toHaveCount(0);
    await expect(field).toHaveValue('@16 Что запланировано?');
    await expect(field).toBeFocused();
    await page.locator('header .path').click();
    await dialog.getByRole('button',{name:'Спросить @2',exact:true}).click();
    await expect(field).toHaveValue('@2 Что запланировано?');
    await page.locator('header .path').click();
    await expect(dialog).toBeVisible();
    await page.keyboard.press('Escape');
    await expect(dialog).toHaveCount(0);
    expect(await page.locator('.feed').innerText()).toBe(before);
    await expect(field).toHaveValue('@2 Что запланировано?');
    await field.clear();
    await menu('/projects');
    await expect(dialog).toHaveCount(0);
    await expect(page.locator('.catalog [data-project="3"]')).toContainText('group3');
    await expect(page.locator('.catalog [data-project="4"]')).toBeDisabled();
    await page.locator('.catalog [data-project="2"]').click();
    await expect(page.locator('.path strong')).toHaveText('Проект');
    await ready();
    await page.getByLabel('Меню',{exact:true}).click();
    await page.locator('.catalog [data-project="0"]').click();
    // The tree always opens the project conversation, even from general chat.
    await expect(page.locator('.path strong')).toHaveText('workspace');
    await ready();
    expect(requests).toBe(0);
  });
});

test('project list shows the previous node check locally and never adds peer names to a summary',async({page},info)=>{
  await page.setViewportSize({width:390,height:844});
  const methods=[];
  await page.route('**/api/peers',route=>{
    const {method}=route.request().postDataJSON();
    methods.push(method);
    return route.fulfill({json:method==='connect'?
      (methods.length===1?{names:['node-silver','node-amber'],session:'local-test'}:{error:'Нет доступа'}):{}});
  });
  let calls=0;
  await withLocalModel(page,info,(_,response)=>{calls++;response.writeHead(500).end()},async({ready})=>{
    const draft=page.getByLabel('Задача',{exact:true});
    const projects=page.getByRole('dialog',{name:'Проекты',exact:true});
    const nodes=page.getByRole('dialog',{name:'Узлы ZeroAgent'});
    const open=()=>page.locator('header .path').click();
    await draft.fill('/chat');
    await draft.press('Enter');
    await expect(page.locator('.path strong')).toHaveText('Общий разговор');
    await ready();
    await open();
    await expect(projects).toContainText('Узлы не проверялись');
    expect(methods).toEqual([]);
    await page.keyboard.press('Escape');
    await page.getByRole('button',{name:'Узлы с моделями',exact:true}).click();
    await expect(nodes).toContainText('node-silver');
    await page.keyboard.press('Escape');
    await expect(nodes).toHaveCount(0);
    await open();
    await expect(projects).toContainText(/Узлы на .*node-silver, node-amber/);
    expect(await projects.evaluate(d=>d.scrollWidth<=d.clientWidth)).toBe(true);
    await projects.getByRole('button',{name:'Сводка в вопрос'}).click();
    await expect(draft).not.toHaveValue(/node-silver/);
    expect(methods).toEqual(['connect','disconnect']);
    await page.getByRole('button',{name:'Узлы с моделями',exact:true}).click();
    await expect(nodes).toContainText('Нет доступа');
    await page.keyboard.press('Escape');
    await open();
    await expect(projects).toContainText('Проверка узлов не удалась');
    await expect(projects).not.toContainText('node-silver');
    await page.keyboard.press('Escape');
    expect(calls).toBe(0);
  });
});

test('read-only @ answers never link into the working directory',async({page},info)=>{
  let calls=0;
  await withLocalModel(page,info,(_,res)=>{
    calls++;
    res.writeHead(200,{'Content-Type':'text/event-stream'});
    for(const [delta,finish_reason] of [[{role:'assistant',content:'Открой same.txt:1'},null],[{},'stop']])
      res.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
    res.end('data: [DONE]\n\n');
  },async({cwd,home,ready})=>{
    const other=info.outputPath('second');
    mkdirSync(other,{recursive:true});
    for(const p of [cwd,other])writeFileSync(join(p,'same.txt'),p===cwd?'current':'other');
    const db=new DatabaseSync(join(home,'projects.db'));
    try{
      db.exec('CREATE TABLE IF NOT EXISTS projects(id INTEGER PRIMARY KEY AUTOINCREMENT,path TEXT UNIQUE NOT NULL)');
      db.prepare('INSERT INTO projects(id,path) VALUES(2,?)').run(other);
    }finally{db.close()}
    const field=page.getByLabel('Задача',{exact:true});
    const showProjects=async()=>{
      await field.fill('/projects');
      await field.press('Enter');
    };
    await showProjects();
    const projects=page.getByRole('dialog',{name:'Проекты',exact:true});
    await expect(projects).toContainText('second');
    await page.keyboard.press('Escape');
    const legacy=new DatabaseSync(join(home,'projects.db'),{readOnly:true});
    try{
      expect(legacy.prepare("SELECT name FROM sqlite_master WHERE name='project_names'").get()).toBeUndefined();
    }finally{legacy.close()}
    await field.fill('@2 Назови первое место');
    await field.press('Enter');
    await page.getByText('Да (y)').click();
    const answer=page.locator('article.delta').last();
    await expect(answer).toContainText('same.txt:1');
    await ready();
    await expect(page.locator('article.brief summary')).toBeVisible();
    await expect(answer.locator('button.source')).toHaveCount(0);
    await expect(page.locator('article.brief button')).toHaveCount(0);
    await showProjects();
    await expect(projects.locator('article').filter({hasText:'second'})).toContainText('@2 · Готово');
    await page.keyboard.press('Escape');
    await page.reload();await ready();
    await expect(answer).toContainText('same.txt:1');
    await expect(page.locator('article.brief summary')).toBeVisible();
    await expect(page.locator('article.brief button')).toHaveCount(0);
    await expect(answer.locator('button.source')).toHaveCount(0);
    expect(calls).toBe(1);
  });
});
