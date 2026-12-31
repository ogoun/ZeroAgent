import {test, expect} from '@playwright/test';
import {DatabaseSync} from 'node:sqlite';
import {readdirSync, writeFileSync} from 'node:fs';
import {createHash} from 'node:crypto';
import {resolve} from 'node:path';
import {withLocalModel} from './test-model.js';

// No payload is needed to read the headers. Use a disposable database initialized
// by bfg itself and ordered synthetic ids for a reproducible insertion cost.
function addEvents(home, count) {
  const folder=resolve(home,'projects');
  const db=new DatabaseSync(resolve(folder,readdirSync(folder)[0],'journal.db'));
  try{
    const first=db.prepare('SELECT coalesce(max(seq),0)+1 n FROM events').get().n;
    db.prepare(`WITH RECURSIVE numbers(n) AS (
      VALUES(1) UNION ALL SELECT n+1 FROM numbers WHERE n < ?
    ) INSERT INTO events(id,run_id,ts,actor,kind,schema_v,payload)
      SELECT cast(printf('%016x',n) AS BLOB),zeroblob(16),'2026-01-02T03:04:05Z',
      'runtime','turn.started',1,'{"text":"private-fixture"}' FROM numbers`).run(count);
    expect(db.prepare('SELECT count(*) n FROM events WHERE seq>=?').get(first).n).toBe(count);
    return first;
  }finally{db.close();}
}

test('virtual list scrolls through 100000 real headers with a bounded DOM',async({page},info)=>{
  test.setTimeout(60000);
  let requests=0,snapshots=0;
  const errors=[];
  page.on('pageerror',err=>errors.push(err.message));
  page.on('request',req=>{if(req.url().endsWith('/api/timeline'))snapshots++;});
  await withLocalModel(page,info,(_,response)=>{requests++;response.writeHead(500).end();},async({home,ready})=>{
    const first=addEvents(home,100002);
    const dir=resolve(home,'projects');
    const db=new DatabaseSync(resolve(dir,readdirSync(dir)[0],'journal.db'));
    try {
      db.prepare("UPDATE events SET kind='private-kind' WHERE seq=?").run(first+100001);
      db.prepare("DELETE FROM events WHERE seq=?").run(first+23);
    } finally {db.close();}
    const response=page.waitForResponse(r=>r.url().endsWith('/api/timeline'));
    await page.getByRole('button',{name:'Лента событий'}).click();
    const result=await response;
    expect(result.status()).toBe(200);
    const id=result.request().postDataJSON();
    const dialog=page.getByRole('dialog',{name:'Лента событий'});
    const list=dialog.getByRole('list');
    const top=list.locator('[aria-posinset="1"]');
    await expect(top).toContainText('#'+(first+100001)+' · unknown');
    await expect(top).toHaveAttribute('aria-setsize','100000');
    await expect(dialog).toContainText('/journal '+(first+1));
    const raw=await result.text();
    expect(raw.includes('private-')).toBe(false);
    const [more,rows]=JSON.parse(raw);
    expect(more).toBe(true);
    expect(rows.length).toBe(100000);
    expect(rows.every((r,i)=>r.length===4 && Number(r[0])===first+i+(i<22?1:2))).toBe(true);
    // Sample animation frames, independently check the row actually painted
    // after each scroll, and report frame intervals including all outliers.
    for(const width of [1280,390]){
      await page.setViewportSize({width,height:844});
      const sample=await list.evaluate(async(el,first)=>{
        const tick=()=>new Promise(resolve=>requestAnimationFrame(resolve));
        el.scrollTop=0;
        await tick();await tick();
        const times=[];
        let before=await tick(),wrong=0;
        for(let i=1;i<=180;i++){
          el.scrollTop=i<=120?i*110:Math.floor((el.scrollHeight-el.clientHeight)*(i-120)/60);
          const now=await tick();
          times.push(now-before);
          before=now;
          const index=Math.floor(el.scrollTop/68);
          const row=el.querySelector('[aria-posinset="'+(index+1)+'"]');
          const seq=first+100001-index-(index>=99978?1:0);
          if(!row || !row.textContent.startsWith('#'+seq+' · '))wrong++;
        }
        return {width:innerWidth,wrong,dom:el.querySelectorAll('[role=listitem]').length,times};
      },first);
      const {times,...summary}=sample;
      const sorted=times.slice().sort((a,b)=>a-b);
      const cadence=sorted[89];
      const slow=times.filter(t=>t>cadence*1.5).length;
      console.log('timeline frames',JSON.stringify({...summary,n:times.length,median:cadence,
        p95:sorted[170],max:sorted.at(-1),slow}));
      await info.attach('frames-'+width,{body:JSON.stringify(times),contentType:'application/json'});
      if(process.env.BFG_TEST_NFR){
        // A consistently throttled page must not pass merely because its median is high.
        expect(cadence).toBeGreaterThan(0);
        expect(cadence).toBeLessThanOrEqual(17);
        expect(slow).toBe(0);
      }
      expect(sample.wrong).toBe(0);
      expect(sample.dom).toBeLessThan(60);
      await expect(list.locator('[aria-posinset="100000"]')).toContainText('#'+(first+1)+' · turn.started');
      expect(await dialog.evaluate(d=>d.scrollWidth<=d.clientWidth)).toBe(true);
    }
    const filter=dialog.getByRole('searchbox',{name:'Поиск событий'});
    const kind=dialog.getByRole('combobox',{name:'Тип события'});
    await page.keyboard.press('Control+f');
    await expect(filter).toBeFocused();
    await filter.fill('#'+(first+23));
    await expect(dialog.getByRole('status')).toContainText('Совпадений нет');
    await expect(list.getByRole('listitem')).toHaveCount(0);
    await filter.fill('#'+(first+24));
    await expect(top).toContainText('#'+(first+24)+' · turn.started');
    await expect(top).toHaveAttribute('aria-setsize','1');
    await kind.selectOption('unknown');
    await expect(dialog.getByRole('status')).toContainText('Совпадений нет');
    await filter.fill('2026-01-02');
    await expect(top).toContainText('#'+(first+100001)+' · unknown');
    await expect(top).toHaveAttribute('aria-setsize','1');
    await page.keyboard.press('Escape');
    await expect(filter).toHaveValue('');
    await expect(kind).toHaveValue('');
    await expect(top).toHaveAttribute('aria-setsize','100000');
    await filter.fill('TURN.START');
    await expect(top).toHaveAttribute('aria-setsize','99999');
    await expect(top).toContainText('#'+(first+100000));
    await filter.fill('private-fixture');
    await expect(dialog.getByRole('status')).toContainText('Совпадений нет');
    await filter.fill(String(rows[0][3]).toUpperCase());
    await expect(top).toHaveAttribute('aria-setsize','100000');
    await expect(list.getByRole('listitem').first()).toBeVisible();
    expect(await dialog.evaluate(d=>d.scrollWidth<=d.clientWidth)).toBe(true);
    await page.screenshot({path:info.outputPath('timeline390.png')});
    await filter.fill('pending');
    await filter.press('Escape');
    await expect(filter).toHaveValue('');
    expect(snapshots).toBe(1);
    await page.keyboard.press('Escape');
    await expect(dialog).toHaveCount(0);
    await page.getByLabel('Задача',{exact:true}).fill('/history');
    await page.getByLabel('Отправить',{exact:true}).click();
    await ready();
    const denied=await page.evaluate(async id=>{
      const post=(body,authenticated)=>fetch('/api/timeline',{method:'POST',
        headers:authenticated?{'X-ZeroAgent':sessionStorage.getItem('zeroagent')}:{},
        body:JSON.stringify(body)}).then(r=>r.status);
      return Promise.all([post(id,false),post(id,true),post({id,path:'other'},true)]);
    },id);
    expect(denied).toEqual([401,409,400]);
    expect(requests).toBe(0);
    expect(errors).toEqual([]);
  });
});

test('journal pages follow the exclusive cursor and stay local on a phone',async({page},info)=>{
  let requests=0;
  await withLocalModel(page,info,(_,response)=>{requests++;response.writeHead(500);response.end();},
  async({ready,home})=>{
    await page.setViewportSize({width:390,height:844});
    const first=addEvents(home,123);
    const send=async command=>{
      await page.getByLabel('Задача',{exact:true}).fill(command);
      await page.getByLabel('Отправить',{exact:true}).click();
      await expect(page.locator('.accepted').last()).toHaveText(command);
      await ready();
    };
    const feed=page.locator('.feed');
    await send('/journal');
    await expect(feed).toContainText('Журнал проекта · события '+(first+23)+'–'+(first+122));
    await expect(feed).toContainText('Предыдущая страница  /journal '+(first+23));
    await send('/journal '+(first+23));
    await expect(feed).toContainText('#'+(first+22)+'  2026-01-02T03:04:05Z');
    await send('/journal 1');
    await expect(feed).toContainText('В этом диапазоне нет событий.');
    await send('/journal 0');
    await expect(feed).toContainText('положительным номером');
    expect((await feed.textContent()).match(/turn\.started/g)).toHaveLength(123);
    await expect(feed).not.toContainText('private-fixture');
    expect(await page.evaluate(()=>document.documentElement.scrollWidth)).toBe(390);
    expect(requests).toBe(0);
  });
});

test('phone shows only approved fields in the offline memory activity report',async({page},info)=>{
  let requests=0;
  await withLocalModel(page,info,(_,response)=>{requests++;response.writeHead(500).end();},
  async({ready,home})=>{
    await page.setViewportSize({width:390,height:844});
    const folder=resolve(home,'projects');
    const db=new DatabaseSync(resolve(folder,readdirSync(folder)[0],'journal.db'));
    try {
      db.exec("INSERT INTO runs(id,project_id,root_id,role,status,created_at,updated_at) VALUES(zeroblob(16),'private-project',zeroblob(16),'top','done','2026-01-02T03:04:05Z','2026-01-02T03:04:05Z')");
      const add=db.prepare("INSERT INTO events(id,run_id,ts,actor,kind,schema_v,payload) VALUES(randomblob(16),zeroblob(16),'2026-01-02T03:04:05Z','runtime',?,1,?)");
      for (const [kind,body] of [
        ['memory.recall',{event:'session_start',state:'hits',tokens:41,text:'private-prompt'}],
        ['memory.write',{op:'checkpoint',kind:'task',outcome:'written',rev:9,reference:'private-ref'}],
        ['memory.snapshot_sent',{trigger:'session_end',sent:false,warnings:['private-warning']}],
        ['memory.write',{op:'private-op',outcome:'private-state'}]
      ]) add.run(kind,JSON.stringify(body));
      add.run('memory.recall',JSON.stringify({event:'prompt',state:'hits',tokens:999}));
      db.exec("UPDATE events SET schema_v=2 WHERE kind='memory.recall' AND json_extract(payload,'$.tokens')=999");
      const history=page.getByRole('dialog',{name:'История памяти'});
      for(const check of [true,false]){
        if(!check){await page.reload();await ready();}
        const before=await page.locator('.feed').innerText();
        await page.getByRole('button',{name:'Меню',exact:true}).click();
        await page.getByRole('button',{name:'История памяти',exact:true}).click();
        for(const s of ['Начало сеанса','41 ток.','Записано','версия 9','Нет подтверждения'])
          await expect(history).toContainText(s);
        await expect(history).not.toContainText('private-');
        await expect(history).not.toContainText('999 ток.');
        await history.getByRole('button',{name:'Подсказки'}).click();
        await expect(history).toContainText('41 ток.');
        await expect(history).not.toContainText('Записано');
        await history.getByRole('button',{name:'Все',exact:true}).click();
        await expect(history).toContainText('Записано');
        await page.screenshot({path:info.outputPath('memory-log.png')});
        await page.keyboard.press('Escape');
        await expect(history).toHaveCount(0);
        expect(await page.locator('.feed').innerText()).toBe(before);
        expect(await page.evaluate(()=>document.documentElement.scrollWidth)).toBe(390);
      }
      expect(requests).toBe(0);
    } finally {db.close();}
  });
});

test('memory activity keeps the run and cursor across filters, back, reload and Esc',async({page},info)=>{
  await withLocalModel(page,info,(_,response)=>response.writeHead(500).end(),async({home,ready})=>{
    const folder=resolve(home,'projects');
    const db=new DatabaseSync(resolve(folder,readdirSync(folder)[0],'journal.db'));
    try {
      db.exec("INSERT INTO runs(id,project_id,root_id,role,status,created_at,updated_at) VALUES(zeroblob(16),'example',zeroblob(16),'top','done','2026-01-02T03:04:05Z','2026-01-02T03:04:05Z')");
      const add=db.prepare("INSERT INTO events(id,run_id,ts,actor,kind,schema_v,payload) VALUES(randomblob(16),zeroblob(16),'2026-01-02T03:04:05Z','runtime',?,1,?)");
      add.run('memory.unavailable',JSON.stringify({reason:'private-value'}));
      db.exec('BEGIN');
      for(let tokens=1;tokens<=101;tokens++)add.run('memory.recall',JSON.stringify({event:'prompt',state:'hits',tokens}));
      db.exec('COMMIT');
      const input=page.getByLabel('Задача',{exact:true});
      const history=page.getByRole('dialog',{name:'История памяти'});
      const entries=history.locator('article');
      await input.fill('/memory activity');
      await input.press('Enter');
      await expect(entries).toHaveCount(100);
      await expect(entries.first()).toContainText('101 ток.');
      await expect(entries.last()).toContainText('2 ток.');
      await history.getByRole('button',{name:'Раньше'}).click();
      await expect(entries).toHaveCount(2);
      await expect(entries.first()).toContainText('1 ток.');
      await history.getByRole('button',{name:'Связь'}).click();
      await expect(entries).toHaveCount(1);
      await expect(entries).toContainText('Без прямого подключения (L0)');
      await expect(history).not.toContainText('private-');
      await history.getByRole('button',{name:'Новее'}).click();
      await expect(history).toContainText('0 из 100');
      await history.getByRole('button',{name:'Обновить'}).click();
      await expect(entries).toHaveCount(100);
      await page.keyboard.press('Escape');
      await expect(history).toHaveCount(0);
      await ready();
    } finally {db.close();}
  });
});

test('memory costs exclude untrusted events and flag incomplete measurements',async({page},info)=>{
  let requests=0;
  await withLocalModel(page,info,(_,response)=>{requests++;response.writeHead(500).end();},
  async({ready,home})=>{
    await page.setViewportSize({width:390,height:844});
    const folder=resolve(home,'projects');
    const db=new DatabaseSync(resolve(folder,readdirSync(folder)[0],'journal.db'));
    try {
      db.exec("INSERT INTO runs(id,project_id,root_id,role,status,created_at,updated_at) VALUES(zeroblob(16),'sample',zeroblob(16),'top','done','2026-01-02T03:04:05Z','2026-01-02T03:04:05Z')");
      const add=db.prepare("INSERT INTO events(id,run_id,ts,actor,kind,schema_v,payload,tainted) VALUES(randomblob(16),zeroblob(16),'2026-01-02T03:04:05Z',?,'memory.recall',?,?,?)");
      const payload={event:'prompt',state:'hits',tokens:41,ms:17,text:'private-prompt'};
      add.run('runtime',1,JSON.stringify(payload),0);
      add.run('runtime',1,JSON.stringify({...payload,tokens:0,ms:100,state:'timeout'}),0);
      add.run('runtime',1,JSON.stringify({...payload,tokens:-5}),0);
      add.run('runtime',1,JSON.stringify(payload),1);
      add.run('tool',1,JSON.stringify(payload),0);
      add.run('runtime',2,JSON.stringify(payload),0);
      for (let i=0;i<101;i++)add.run('runtime',1,JSON.stringify({...payload,tokens:1,ms:1}),0);
      await page.getByRole('button',{name:'Меню',exact:true}).click();
      await page.getByRole('button',{name:'Расход памяти',exact:true}).click({timeout:3000});
      await expect(page.locator('.accepted').last()).toHaveText('/cost memory');
      await ready();
      const feed=page.locator('.feed');
      for(const check of [true,false]){
        if(!check){await page.reload();await ready();}
        for(const s of ['Расходы дерева','Запросов 0','Подсказки памяти','измерено 103 из 104',
          'оценка 142 ток.','сумма времени 218 мс','ошибок 1'])
          await expect(feed).toContainText(s);
        await expect(feed).not.toContainText('private-prompt');
        expect(await page.evaluate(()=>document.documentElement.scrollWidth)).toBe(390);
      }
      expect(requests).toBe(0);
    } finally {db.close();}
  });
});

test('session link is bound to the project and server and survives reload',async({page},info)=>{
  let requests=0;
  await withLocalModel(page,info,(_,response)=>{requests++;response.writeHead(500).end();},
  async({ready,home})=>{
    await page.setViewportSize({width:390,height:844});
    const folder=resolve(home,'projects'), project=readdirSync(folder)[0];
    const db=new DatabaseSync(resolve(folder,project,'journal.db'));
    const server='https://memory.example.invalid';
    const run='00000000-0000-0000-0000-000000000000';
    const link=server+'/#/sessions/za-'+project+'-'+run;
    const setServer=url=>writeFileSync(resolve(home,'config.toml'),'[memory]\nurl="'+url+'"\n');
    const history=page.getByRole('dialog',{name:'История памяти'});
    const checkHistory=async allowed=>{
      const before=await page.locator('.feed').innerText();
      await page.getByRole('button',{name:'Меню',exact:true}).click();
      await page.getByRole('button',{name:'История памяти',exact:true}).click();
      await expect(history).toBeVisible();
      const anchor=history.getByRole('link');
      if(allowed){
        await expect(anchor).toHaveAttribute('href',link);
        await expect(anchor).toHaveAttribute('rel','noopener noreferrer');
        await expect(anchor).toHaveAttribute('target','_blank');
        await expect(anchor).toContainText('memory.example.invalid');
        await page.screenshot({path:info.outputPath('history-link.png')});
      }else await expect(anchor).toHaveCount(0);
      await expect(history).not.toContainText('ignored.example.invalid');
      expect(await history.evaluate(el=>el.clientWidth===el.scrollWidth)).toBe(true);
      await page.keyboard.press('Escape');
      await expect(history).toHaveCount(0);
      expect(await page.locator('.feed').innerText()).toBe(before);
    };
    let remote=0;
    await page.route('https://*.example.invalid/**',route=>{remote++;return route.abort();});
    try {
      db.exec("INSERT INTO runs(id,project_id,root_id,role,status,created_at,updated_at) VALUES(zeroblob(16),'sample',zeroblob(16),'top','done','2026-01-02T03:04:05Z','2026-01-02T03:04:05Z')");
      const add=db.prepare("INSERT INTO events(id,run_id,ts,actor,kind,schema_v,payload) VALUES(randomblob(16),zeroblob(16),'2026-01-02T03:04:05Z','runtime',?,1,?)");
      add.run('memory.connected',JSON.stringify({level:'L2',url:'https://ignored.example.invalid',
        session_hash:createHash('sha256').update(link).digest('hex')}));
      add.run('memory.recall',JSON.stringify({event:'session_start',state:'hits',tokens:41}));
      const menuLink=async()=>{
        await page.getByRole('button',{name:'Меню',exact:true}).click();
        await page.getByRole('button',{name:'Сеанс в ZeroAIMemory',exact:true}).click();
      };
      const open=async()=>{
        const field=page.getByLabel('Задача',{exact:true});
        await field.fill('/memory session');
        await field.press('Enter');
        await expect(page.locator('.accepted').last()).toHaveText('/memory session');
        await ready();
      };
      setServer('https://other.example.invalid');
      await checkHistory(false);
      await menuLink();
      await expect(page.getByRole('dialog')).toContainText('пока нет подтверждённой ссылки');
      await page.keyboard.press('Escape');
      await open();
      await expect(page.locator('.feed')).toContainText('Нет подтверждённой ссылки');
      await expect(page.locator('.feed a')).toHaveCount(0);
      setServer(server+'/');
      await checkHistory(true);
      const visits=[];
      await page.context().route('https://*.example.invalid/**',route=>{
        visits.push([route.request().url(),route.request().headers().referer]);
        return route.fulfill({contentType:'text/html',body:'memory'});
      });
      const pending=page.waitForEvent('popup');
      const before=await page.locator('.feed').innerText();
      await menuLink();
      const sessionTab=await pending;
      await expect(sessionTab).toHaveURL(link);
      expect(await sessionTab.evaluate(()=>window.opener===null)).toBe(true);
      expect(visits).toEqual([[server+'/',undefined]]);
      expect(await page.locator('.feed').innerText()).toBe(before);
      await sessionTab.close();
      await open();
      for (const reload of [false,true]) {
        if(reload){await page.reload();await ready();}
        const anchor=page.locator('.feed a');
        await expect(anchor).toHaveAttribute('href',link);
        await expect(anchor).toHaveAttribute('rel','noopener noreferrer');
        await expect(anchor).toHaveAttribute('target','_blank');
        await expect(anchor).toContainText('memory.example.invalid');
        await expect(page.locator('.feed')).not.toContainText('ignored.example.invalid');
        expect(await page.evaluate(()=>document.documentElement.scrollWidth)).toBe(390);
      }
      db.exec("UPDATE events SET tainted=1 WHERE kind='memory.recall'");
      await checkHistory(false);
      await open();
      await expect(page.locator('.feed article').last()).toContainText('Нет подтверждённой ссылки');
      db.exec("UPDATE events SET tainted=0 WHERE kind='memory.recall'");
      add.run('memory.connected',JSON.stringify({level:'L2'}));
      await checkHistory(false);
      await open();
      await expect(page.locator('.feed article').last()).toContainText('Нет подтверждённой ссылки');
      await expect(page.locator('.feed a')).toHaveCount(1);
      expect(requests+remote).toBe(0);
    } finally {db.close();}
  });
});

test('phone shows pending memory writes and the event journal without sending data',async({page},info)=>{
  let requests=0;
  await withLocalModel(page,info,(_,response)=>{requests++;response.writeHead(500);response.end();},
  async({ready,home})=>{
    await page.setViewportSize({width:390,height:844});
    const folder=resolve(home,'projects');
    const db=new DatabaseSync(resolve(folder,readdirSync(folder)[0],'journal.db'));
    const menu=async (label,section)=>{
      await page.getByRole('button',{name:'Меню',exact:true}).click();
      if(section){
        const group=page.getByRole('navigation').getByRole('button',{name:section,expanded:false});
        if(await group.isVisible())await group.click();
      }
      await page.getByRole('button',{name:label,exact:true}).click({timeout:3000});
    };
    const feed=page.locator('.feed');
    try {
      await menu('Отправить очередь');
      await expect(feed).toContainText('Нет записей для отправки');
      await ready();
      const add=db.prepare("INSERT INTO memory_outbox(scope,idem_key,request,state,last_error) VALUES('private-scope',?,cast('private-body' as BLOB),?,'private-error')");
      for (const [i,state] of ['pending','failed','pending','sent','dropped'].entries())add.run('private-key-'+i,state);
      db.exec("UPDATE memory_outbox SET created_at=datetime('now','-31 days') WHERE idem_key IN ('private-key-0','private-key-1','private-key-3')");
      await menu('Очередь памяти');
      const panel=page.getByRole('dialog',{name:'Очередь памяти'});
      await expect(panel).toContainText('Ожидают отправки 2 · Ошибки 1 · ждут 30 дней и дольше 1');
      await expect(panel).not.toContainText('private-');
      await page.keyboard.press('Escape');
      const task=page.getByLabel('Задача',{exact:true});
      await task.fill('/memory outbox');
      await task.press('Enter');
      await expect(feed).toContainText('Ожидают отправки 2 · Ошибки 1 · ждут 30 дней и дольше 1');
      await expect(feed).toContainText('Настройки → Очередь памяти');
      await expect(feed).not.toContainText('bfg memory outbox');
      await ready();
      db.exec("UPDATE memory_outbox SET last_error='forbidden', attempts=2 WHERE state='failed'");
      db.exec("UPDATE memory_outbox SET created_at='private-time' WHERE idem_key='private-key-2'");
      for(let i=5;i<30;i++)add.run('private-key-'+i,'pending');
      const payloads=[];
      page.on('response',async r=>{
        if(r.ok()&&r.url().endsWith('/api/memory')&&r.request().postDataJSON().action==='queue'){
          payloads.push(await r.text());
        }
      });
      await menu('Настройки');
      const request=page.waitForRequest(r=>r.url().endsWith('/api/memory'));
      await page.getByRole('dialog',{name:'Настройки',exact:true}).getByRole('button',{name:'Очередь памяти'}).click();
      const queue=page.getByRole('dialog',{name:'Очередь памяти'});
      const rows=queue.locator('output');
      await expect(rows).toHaveCount(25);
      const query=(await request).postDataJSON();
      const status=body=>page.evaluate(async body=>(await fetch('/api/memory',{
        method:'POST',headers:{'X-ZeroAgent':sessionStorage.getItem('zeroagent')},body:JSON.stringify(body)
      })).status,body);
      expect(await status({...query,after:'-1'})).toBe(400);
      expect(await status({...query,project:'.'})).toBe(400);
      expect(await status({...query,id:query.id-1})).toBe(409);
      await expect(queue).toContainText('Ожидают отправки 27 · Ошибки 1');
      await expect(rows.nth(1)).toContainText('Ошибка · Попыток 2 · Недостаточно прав');
      await expect(rows.nth(2)).toContainText('Дата неизвестна');
      await expect(queue).not.toContainText('private-');
      expect(await queue.evaluate(el=>el.scrollWidth<=el.clientWidth)).toBe(true);
      db.exec("UPDATE memory_outbox SET state='sent' WHERE idem_key='private-key-0'");
      await queue.getByText('Далее',{exact:true}).click();
      await expect(rows).toHaveCount(3);
      await expect(rows.first()).toContainText('#28 · ');
      await expect(queue.getByText('Далее',{exact:true})).toBeHidden();
      await queue.getByText('Обновить',{exact:true}).click();
      await expect(rows).toHaveCount(25);
      await expect(rows.first()).toContainText('#2 · ');
      await expect.poll(()=>payloads.length).toBe(3);
      expect(payloads.join('')).not.toContain('private-');
      await queue.getByRole('button',{name:'Отправить очередь'}).click();
      await expect(page.getByText(/Отправить ожидающие записи/)).toBeVisible();
      expect(await status(query)).toBe(409);
      await page.reload();
      await page.getByText('Нет (N)',{exact:true}).click();
      await expect(feed).toContainText('Отправка отменена');
      await ready();
      // Reload folds the navigation groups at phone width.
      await menu('Журнал событий',/^Разговор/);
      await expect(feed).toContainText('/journal');
      await ready();
      await expect(feed).not.toContainText('private-');
      expect(db.prepare('SELECT sum(attempts) AS n FROM memory_outbox').get().n).toBe(2);
      expect(await page.evaluate(()=>document.documentElement.scrollWidth)).toBe(390);
      expect(requests).toBe(0);
    } finally {db.close();}
  });
});

// Use a second SQLite connection in the isolated profile. All new rows are
// above the first cursor, so a moving tail must not shift older pages.
function startWriter(home) {
  const folder=resolve(home,'projects');
  const db=new DatabaseSync(resolve(folder,readdirSync(folder)[0],'journal.db'));
  db.exec('PRAGMA busy_timeout=1000');
  const append=db.prepare(`INSERT INTO events(id,run_id,ts,actor,kind,schema_v,payload)
    VALUES(cast(printf('w%015x',?) AS BLOB),zeroblob(16),'2026-01-02T03:04:06Z',
      'runtime','turn.started',1,'{"text":"private-writer"}')`);
  let count=0,error;
  const timer=setInterval(()=>{
    try { append.run(count);count++; }
    catch(e){clearInterval(timer);error=e;}
  },15);
  return {
    count:()=>count,
    close(){
      clearInterval(timer);
      db.close();
      if(error)throw error;
    }
  };
}

for (const concurrent of [false,true]) test('one million journal events, 100 browser pages with render acknowledgement'+
  (concurrent?' on a phone with concurrent writes':''),async({page},info)=>{
  test.skip(!process.env.BFG_TEST_NFR,'Timing checks are opt-in on a quiet host');
  test.setTimeout(150000);
  let requests=0;
  await withLocalModel(page,info,(_,response)=>{requests++;response.writeHead(500);response.end();},
  async({ready,home})=>{
    const first=addEvents(home,1000000);
    const samples=[];
    if(concurrent)await page.setViewportSize({width:390,height:844});
    const writer=concurrent?startWriter(home):null;
    let activePages=0;
    async function readPage(i) {
      const before=first+1000000-((i*37)%100)*10000;
      const title='Журнал проекта · события '+(before-100)+'–'+(before-1);
      await page.getByLabel('Задача',{exact:true}).fill('/journal '+before);
      const startCount=writer?.count();
      const time=await page.evaluate(({title,last,before})=>new Promise((resolve,reject)=>{
        const timer=setTimeout(()=>{observer.disconnect();reject(Error('missing page'));},4000);
        const observer=new MutationObserver(records=>{
          for(const record of records){
            const row=record.target.closest?.('article') || document.querySelector('.stream article:last-child');
            if(!row?.textContent.includes(title)||!row.textContent.includes(last))continue;
            const ids=Array.from(row.textContent.matchAll(/#(\d+)  /g),m=>Number(m[1]));
            if(ids.length!==100 || ids.some((id,i)=>id!==before-100+i)){
              observer.disconnect();clearTimeout(timer);reject(Error('missing, duplicate or shifted rows'));return;
            }
            observer.disconnect();
            requestAnimationFrame(()=>requestAnimationFrame(()=>{
              clearTimeout(timer);
              if(!row.getClientRects().length)reject(Error('hidden journal'));
              resolve(performance.now()-start);
            }));
            return;
          }
        });
        observer.observe(document.querySelector('.stream'),{childList:true,subtree:true,characterData:true});
        const start=performance.now();
        document.querySelector('button.submit').click();
      }),{title,last:'#'+(before-1)+'  ',before});
      if(writer && writer.count()>startCount)activePages++;
      samples.push(time);
      await ready();
    }
    try{for(let i=0;i<100;i++)await readPage(i);}
    finally{writer?.close();}
    if(writer){
      expect(activePages).toBeGreaterThanOrEqual(75);
      expect(await page.evaluate(()=>document.documentElement.scrollWidth)).toBe(390);
    }
    await expect(page.locator('.feed')).not.toContainText('private-');
    expect(requests).toBe(0);
    await info.attach('page-times',{body:JSON.stringify(samples),contentType:'application/json'});
    samples.sort((a,b)=>a-b);
    console.log('journal page click to frame, ms',JSON.stringify({n:samples.length,p95:samples[94],max:samples.at(-1),writes:writer?.count(),activePages}));
    expect(samples[0]).toBeGreaterThan(0);
    expect(samples[94]).toBeLessThanOrEqual(100);
  });
});
