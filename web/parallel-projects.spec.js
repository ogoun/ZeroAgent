import {test,expect} from '@playwright/test';
import {DatabaseSync} from 'node:sqlite';
import {mkdirSync} from 'node:fs';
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
    await tree.click();
    await row(2).click();
    await expect(page.locator('#answer')).toBeVisible();
    await page.keyboard.press('Escape');
    await ready();
    await page.reload();
    await expect(page.locator('.path strong')).toHaveText('other');
    await expect(page.locator('.feed')).toContainText('Bravo ready');
    await expect(page.locator('.feed')).not.toContainText('Alpha ready');
    // Close just this conversation. A fresh worker has no in-memory state.
    await send(page,'/exit');
    await expect(page.locator('.path strong')).toHaveText('workspace');
    await ready();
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
