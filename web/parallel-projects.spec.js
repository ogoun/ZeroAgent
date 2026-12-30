import {test,expect} from '@playwright/test';
import {DatabaseSync} from 'node:sqlite';
import {mkdirSync,readFileSync,writeFileSync} from 'node:fs';
import {join} from 'node:path';
import {withLocalModel} from './test-model.js';

function finish(res,content){
  res.writeHead(200,{'Content-Type':'text/event-stream'});
  for(const [delta,finish_reason] of [[{role:'assistant',content},null],[{},'stop']])
    res.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
  res.end('data: [DONE]\n\n');
}
const send=async(page,text)=>{
  const box=page.getByLabel('Задача',{exact:true});
  await box.fill(text);
  await box.press('Enter');
};
test('two projects run together, keep models and drafts, and route attention and replies',async({page},info)=>{
  test.setTimeout(80000);
  await page.setViewportSize({width:1400,height:950});
  const requests=[],failures=[];
  page.on('pageerror',e=>failures.push(e.message));
  await withLocalModel(page,info,(messages,res)=>{
    requests.push({messages,res});
    if(requests.length>1)finish(res,'Bravo ready');
  },async({home,ready})=>{
    const second=info.outputPath('other');
    mkdirSync(second,{recursive:true});
    const db=new DatabaseSync(join(home,'projects.db'));
    try{
      db.exec('CREATE TABLE IF NOT EXISTS projects(id INTEGER PRIMARY KEY AUTOINCREMENT,path TEXT UNIQUE NOT NULL)');
      db.prepare('INSERT INTO projects(id,path) VALUES(2,?)').run(second);
    }finally{db.close()}
    const tree=page.locator('.catalog>button'), row=n=>page.locator('.catalog [data-project="'+n+'"]');
    const box=page.getByLabel('Задача',{exact:true});
    await expect(tree).toHaveAttribute('aria-expanded','false');
    await send(page,'Расскажи о протоколе HTTP, Alpha');
    await expect.poll(()=>requests.length).toBe(1);
    await box.fill('Alpha draft');
    await tree.click();
    await expect(row(0)).toContainText('В работе');
    await row(2).click();
    await expect(page.locator('.path strong')).toHaveText('other');
    await ready();
    await expect(box).toHaveValue('');
    await send(page,'/trust');
    await page.getByText('Да (y)').click();
    await ready();
    await send(page,'/model second');
    await expect(page.locator('.feed')).toContainText('second');
    await ready();
    await send(page,'Расскажи о протоколе HTTP, Bravo');
    await expect(page.locator('.feed')).toContainText('Bravo ready');
    await ready();
    expect(JSON.stringify(requests[1].messages)).not.toContain('Alpha');
    await expect(row(2)).toContainText('second');
    await expect(row(0)).toContainText('first');
    finish(requests[0].res,'Alpha ready');
    await send(page,'/project open');
    await expect(page.locator('#answer')).toBeVisible();
    await row(0).click();
    await expect(page.locator('.feed')).toContainText('Alpha ready');
    await expect(page.locator('.feed')).not.toContainText('Bravo ready');
    await expect(box).toHaveValue('Alpha draft');
    await expect(row(2)).toContainText('Нужен ответ');
    await page.locator('nav').screenshot({path:info.outputPath('tree.png')});
    await send(page,'/quit');
    await expect(page.locator('.feed')).toContainText('Другие проекты работают');
    await tree.click();
    await expect(tree.locator('small')).toContainText('1');
    await box.fill('Unsubmitted Alpha');
    await tree.click();
    await row(2).click();
    await expect(page.locator('#answer')).toBeVisible();
    await page.keyboard.press('Escape');
    await ready();
    await expect(box).toHaveValue('');
    await box.fill('Unsubmitted Bravo');
    await page.reload();
    await expect(page.locator('.path strong')).toHaveText('other');
    await expect(page.locator('.feed')).toContainText('Bravo ready');
    await expect(page.locator('.feed')).not.toContainText('Alpha ready');
    await expect(box).toHaveValue('Unsubmitted Bravo');
    // Close just this conversation. A fresh worker has no in-memory state.
    await send(page,'/exit');
    await expect(page.locator('.path strong')).toHaveText('workspace');
    await ready();
    await expect(box).toHaveValue('Unsubmitted Alpha');
    await tree.click();
    await row(2).click();
    await expect(page.locator('.path strong')).toHaveText('other');
    await ready();
    await expect(page.locator('.feed')).toContainText('Bravo ready');
    await send(page,'Продолжи прошлый ответ');
    await expect.poll(()=>requests.length).toBe(3);
    await ready();
    expect(JSON.stringify(requests[2].messages)).toContain('Bravo ready');
    expect(JSON.stringify(requests[2].messages)).not.toContain('Alpha ready');
    await row(0).click();
    await expect(page.locator('.path strong')).toHaveText('workspace');
    await ready();
    await box.fill('Keep draft on exit');
    await row(2).click();
    await expect(page.locator('.path strong')).toHaveText('other');
    await ready();
    await send(page,'/new');
    await expect(page.locator('.feed')).toContainText('Новый разговор');
    await ready();
    await send(page,'/exit');
    await expect(page.locator('.path strong')).toHaveText('workspace');
    await ready();
    await expect(box).toHaveValue('Keep draft on exit');
    await row(2).click();
    await expect(page.locator('.path strong')).toHaveText('other');
    await ready();
    await expect(page.locator('.workspace')).not.toContainText('Bravo ready');
    await row(0).click();
    await expect(page.locator('.path strong')).toHaveText('workspace');
    await ready();
    expect(failures).toEqual([]);
  },{script:true,twoModels:true});
});

test('reopen child from tree after full bfg restart',async({page},info)=>{
  test.setTimeout(80000);
  await page.setViewportSize({width:1400,height:950});
  const tree=page.locator('.catalog>button'),row=n=>page.locator('.catalog [data-project="'+n+'"]');
  const label=page.locator('.path strong');
  let modelPort;
  const requests=[];
  const answer=(messages,res)=>{requests.push(messages);finish(res,'Memory of second project, verification 7825')};
  await withLocalModel(page,info,answer,async({home,ready,endpointUrl})=>{
    // Keep the endpoint identity stable across the two bfg processes.
    modelPort=Number(new URL(endpointUrl).port);
    const second=info.outputPath('other');
    mkdirSync(second,{recursive:true});
    const db=new DatabaseSync(join(home,'projects.db'));
    try{
      db.exec('CREATE TABLE IF NOT EXISTS projects(id INTEGER PRIMARY KEY AUTOINCREMENT,path TEXT UNIQUE NOT NULL)');
      db.prepare('INSERT INTO projects(id,path) VALUES(2,?)').run(second);
    }finally{db.close()}
    await tree.click();
    await row(2).click();
    await expect(label).toHaveText('other');
    await ready();
    await send(page,'/trust');
    await page.getByText('Да (y)').click();
    await ready();
    await send(page,'/model second');
    await expect(page.locator('.feed')).toContainText('second');
    await ready();
    await send(page,'Расскажи о протоколе HTTP, Bravo');
    await expect(page.locator('.feed')).toContainText('verification 7825');
    await ready();
    await row(0).click();
    await expect(label).toHaveText('workspace');
    await ready();
  },{script:true,twoModels:true});
  await withLocalModel(page,info,answer,async({ready})=>{
    await expect(label).toHaveText('workspace');
    await expect(page.locator('.workspace')).not.toContainText('verification 7825');
    await tree.click();
    await row(2).click();
    await expect(label).toHaveText('other');
    await ready();
    await expect(row(2)).toContainText('second');
    await expect(page.locator('.feed')).toContainText('verification 7825');
    await send(page,'Продолжи прошлый ответ');
    await expect.poll(()=>requests.length).toBe(2);
    expect(JSON.stringify(requests[1])).toContain('verification 7825');
    await ready();
    await row(0).click();
    await expect(label).toHaveText('workspace');
    await ready();
  },{script:true,trusted:null,modelPort});
});

for (const legacy of [false,true]) test('direct launches share the tree and respect forget, legacy='+legacy,async({page},info)=>{
  test.setTimeout(80000);
  await page.setViewportSize({width:1400,height:950});
  const first=info.outputPath('First project'), second=info.outputPath('Second project');
  const tree=page.locator('.catalog>button');
  const rows=page.locator('.catalog [data-project]');
  const answer=(_,res)=>finish(res,'Only in the first project 1462');
  let modelPort,profile;
  await withLocalModel(page,info,answer,async({home,ready,endpointUrl})=>{
    profile=home;
    modelPort=Number(new URL(endpointUrl).port);
    await send(page,'Расскажи о протоколе HTTP');
    await expect(page.locator('.feed')).toContainText('first project 1462');
    await ready();
  },{script:true,cwd:first});
  if(legacy){
    // Simulate the pre-registration catalogue, keeping the real project journal.
    const db=new DatabaseSync(join(profile,'projects.db'));
    try {db.exec('DELETE FROM projects; DROP TABLE seen_journals')} finally {db.close()}
  }
  await withLocalModel(page,info,answer,async({ready})=>{
    await expect(page.locator('nav h3:text-is("Проекты") + .catalog')).toHaveCount(1);
    await expect(tree).toHaveAttribute('aria-expanded','false');
    await tree.click();
    await expect(rows).toHaveCount(2);
    const other=rows.filter({hasText:'First project'});
    const number=await other.getAttribute('data-project');
    await other.click();
    await expect(page.locator('.path strong')).toHaveText('First project');
    await expect(page.locator('.feed')).toContainText('first project 1462');
    await ready();
    await rows.filter({hasText:'Second project'}).click();
    await expect(page.locator('.path strong')).toHaveText('Second project');
    await ready();
    if(legacy){
      await send(page,'/project forget '+number);
      await page.getByText('Да (y)').click();
      await ready();
    }else{
      const marker=join(first,'keep.txt');
      writeFileSync(marker,'keep');
      const remove=page.getByRole('button',{name:'Удалить из списка · First project',exact:true});
      await remove.click();
      const d=page.locator('dialog.forget-project');
      await expect(d).toContainText(first);
      await expect(d.getByText('Отмена')).toBeFocused();
      await page.keyboard.press('Escape');
      await expect(other).toHaveCount(1);
      await remove.click();
      await d.getByText('Удалить из списка',{exact:true}).click();
      await expect(rows).toHaveCount(1);
      await page.reload();
      await ready();
      await tree.click();
      await expect(rows).toHaveCount(1);
      expect(readFileSync(marker,'utf8')).toBe('keep');
    }
  },{script:true,cwd:second,modelPort});
  await withLocalModel(page,info,answer,async()=>{
    await tree.click();
    await expect(rows).toHaveCount(1);
    await expect(rows).toContainText('Second project');
  },{script:true,cwd:second,modelPort,trusted:true});
});

test('phone forgets missing folders and keeps an active project',async({page},info)=>{
  const pending=[];
  await page.setViewportSize({width:344,height:660});
  await withLocalModel(page,info,(_,res)=>{pending.push(res)},async({home,ready})=>{
    const db=new DatabaseSync(join(home,'projects.db'));
    const gone=info.outputPath('missing');
    try {db.prepare('INSERT INTO projects(path) VALUES(?)').run(gone)} finally {db.close()}
    const tree=page.locator('.catalog>button');
    const menu=page.locator('.toggle');
    await menu.click();
    await tree.click();
    await expect(page.locator('.catalog [data-project]').filter({hasText:'missing'})).toBeDisabled();
    await page.getByRole('button',{name:'Удалить из списка · missing'}).click();
    const d=page.locator('dialog.forget-project');
    await expect(d).toBeInViewport({ratio:0.99});
    await d.getByText('Удалить из списка',{exact:true}).click();
    await expect(page.locator('.catalog [data-project]')).toHaveCount(1);
    await page.keyboard.press('Escape');
    await send(page,'Что такое HTTP?');
    await expect.poll(()=>pending.length).toBe(1);
    await menu.click();
    await expect(page.locator('.catalog .unlist')).toBeDisabled({timeout:8000});
    finish(pending.shift(),'Ready');
    await ready();
    await expect(page.locator('.catalog .unlist')).toBeEnabled({timeout:8000});
    await page.locator('.catalog .unlist').click();
    await d.getByText('Удалить из списка',{exact:true}).click();
    await expect(page.locator('.catalog [data-project]')).toHaveCount(0);
    await page.keyboard.press('Escape');
    await expect(page.locator('.feed')).toContainText('Ready');
  },{script:true});
});
