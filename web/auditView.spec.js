import {test,expect} from '@playwright/test';
import {DatabaseSync} from 'node:sqlite';
import {readdirSync} from 'node:fs';
import {resolve} from 'node:path';
import {randomUUID} from 'node:crypto';
import {withLocalModel} from './test-model.js';

test('project audit, explicit verification, older pages and a broken chain',async({page},info)=>{
  let calls=0;
  const privateText=randomUUID();
  await withLocalModel(page,info,(_,response)=>{calls++;response.writeHead(500).end()},async({home,cwd})=>{
    await page.setViewportSize({width:390,height:844});
    const before=await page.locator('.feed').innerText();
    const draft=page.getByLabel('Задача',{exact:true});
    await draft.fill('Черновик');
    await page.getByLabel('Меню',{exact:true}).click();
    await page.getByRole('button',{name:'Настройки',exact:true}).click();
    const settings=page.getByRole('dialog',{name:'Настройки',exact:true});
    const d=page.getByRole('dialog',{name:'Журнал доступа',exact:true});
    async function read(parent,name){
      const response=page.waitForResponse(r=>r.url().endsWith('/api/settings')&&r.request().postDataJSON().audit);
      await parent.getByRole('button',{name,exact:true}).click();
      const r=await response;
      expect(r.status()).toBe(200);
      const text=await r.text();
      for(const value of [privateText,home,cwd,'127.0.0.1','target','payload','prev_hash'])expect(text).not.toContain(value);
      return [r.request().postDataJSON(),JSON.parse(text)];
    }
    const [{id},initial]=await read(settings,'Журнал доступа');
    expect(initial.verified).toBeNull();
    await expect(d).toContainText('Проекту дано доверие');
    const invalid=payload=>page.evaluate(async payload=>(await fetch('/api/settings',{
      method:'POST',headers:{'X-ZeroAgent':sessionStorage.getItem('zeroagent')},body:JSON.stringify(payload)
    })).status,payload);
    for(const obj of [{audit:false},{before:'0'},{before:'abc'},{before:2},{actor:'user'}])
      expect(await invalid({id,audit:true,...obj})).toBe(400);
    expect(await invalid({id:0,audit:true})).toBe(409);
    const [,valid]=await read(d,'Проверить целостность');
    expect(valid.verified).toBe(true);
    await expect(d).toContainText('Цепочка записей цела');
    const folder=resolve(home,'projects');
    const db=new DatabaseSync(resolve(folder,readdirSync(folder)[0],'journal.db'));
    try{
      const insert=db.prepare('INSERT INTO audit(prev_hash,hash,actor,action,target,payload,ts) VALUES(?,?,?,?,?,?,?)');
      db.exec('BEGIN');
      for(let i=0;i<53;i++)insert.run(privateText,privateText,i%2?'user':privateText,
        i%2?'approval.resolved':privateText,privateText,
        JSON.stringify({approved:i%3===0,note:privateText,kind:'approval'}),Date.now());
      db.exec('COMMIT');
    }finally{db.close()}
    const [,latest]=await read(d,'Обновить');
    expect(latest.rows).toHaveLength(50);
    expect(latest.verified).toBeNull();
    await expect(d).toContainText('Действие отклонено');
    await expect(d).toContainText('Действие разрешено');
    await expect(d).toContainText('Другое событие');
    await expect(d).not.toContainText('Цепочка записей цела');
    await expect(d).not.toContainText(privateText);
    const [,older]=await read(d,'Раньше');
    expect(older.rows.length).toBe(3+initial.rows.length);
    expect(BigInt(older.rows[0].seq)).toBe(BigInt(latest.rows.at(-1).seq)-1n);
    await expect(d).toContainText('Проекту дано доверие');
    const [,again]=await read(d,'Новее');
    expect(again.rows).toEqual(latest.rows);
    const [,broken]=await read(d,'Проверить целостность');
    expect(broken.verified).toBe(false);
    await expect(d).toContainText('Нарушена целостность');
    await expect(d).not.toContainText(privateText);
    expect(await d.evaluate(n=>n.scrollWidth<=n.clientWidth)).toBe(true);
    await expect(d.locator('section')).toBeInViewport();
    for(const button of await d.locator('footer button:visible').all())
      await expect(button).toBeInViewport({ratio:1});
    expect(await d.locator('section').evaluate(n=>n.scrollHeight>n.clientHeight)).toBe(true);
    await d.locator('section').evaluate(n=>n.scrollTop=n.scrollHeight);
    await expect(d.getByRole('button',{name:'Закрыть журнал доступа'})).toBeInViewport();
    await d.locator('section').evaluate(n=>n.scrollTop=0);
    await page.screenshot({path:info.outputPath('audit390.png')});
    await page.keyboard.press('Escape');
    await expect(d).toHaveCount(0);
    await expect(settings).toBeVisible();
    await page.keyboard.press('Escape');
    await expect(draft).toHaveValue('Черновик');
    expect(await page.locator('.feed').innerText()).toBe(before);
    expect(calls).toBe(0);
  });
});
