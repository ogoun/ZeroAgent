import {test, expect} from '@playwright/test';
import {writeFileSync, readdirSync} from 'node:fs';
import {resolve} from 'node:path';
import {DatabaseSync} from 'node:sqlite';
import {withLocalModel} from './test-model.js';

for (const skip of [false,true]) test('200 articles, pause and revise the last 100, skip='+skip,async({page},info)=>{
  test.setTimeout(90000);
  let requests=0;
  await withLocalModel(page,info,(_,response)=>{requests++;response.writeHead(500).end();},async({cwd,home})=>{
    const file=resolve(cwd,'articles.jsonl');
    const data=Array.from({length:200},(_,i)=>JSON.stringify({
      text:'private-body '+(i<50?'Тест ТЕСТ':i>=180?'Сеть':'остальное'), url:'../ignored'
    })).join('\n');
    const feed=page.locator('.feed');
    const send=async command=>{
      const count=await page.locator('.accepted').count();
      await page.getByLabel('Задача',{exact:true}).fill(command);
      await page.getByLabel('Отправить',{exact:true}).click();
      await expect(page.locator('.accepted')).toHaveCount(count+1);
      await expect(page.locator('.badge')).toHaveText('Готов к работе',{timeout:30000});
    };
    writeFileSync(file,data);
    await send('/articles --step articles.jsonl | тест');
    await expect(feed).toContainText('Разобрано 100 из 200');
    await expect(feed).toContainText('строки 1–100 · совпадения в 50 из 100');
    const id=(await feed.innerText()).match(/--next ([0-9a-f-]{36}) /i)[1];
    await send('/progress');
    await expect(feed).toContainText('выполнено 100 · в работе 0 · готовы 100');
    await page.reload();
    await expect(page.locator('.badge')).toHaveText('Готов к работе');
    const next='/articles --next '+id+(skip?' --skip 101,180-182,200':'')+' articles.jsonl | сеть';
    writeFileSync(file,data+'\n');
    await send(next);
    await expect(feed).toContainText('Состав подборки или состояние очереди изменились');
    writeFileSync(file,data);
    if(skip){
      await send('/articles --next '+id+' --skip 99-102 articles.jsonl | сеть');
      await expect(feed).toContainText('Укажите номера оставшихся статей');
    }
    await send(next);
    const done=skip?195:200;
    await expect(feed).toContainText('Разобрано '+done+' из 200');
    await expect(feed).toContainText('План 1 → 2 · фраза изменена · сохранено 100 · к выполнению '+(done-100)+' · отменено '+(200-done));
    if(skip){
      await expect(feed).toContainText('Сняты строки 101, 180, 181, 182, 200');
      await expect(feed).toContainText('Версия 2 · строки 102–199 без снятых · совпадения в 17 из 95');
      await expect(feed).not.toContainText('181×1');
      await expect(feed).toContainText('183×1');
    }else{
      await expect(feed).toContainText('Версия 2 · строки 101–200 · совпадения в 20 из 100');
      await expect(feed).toContainText('181×1');
    }
    await expect(feed).not.toContainText('private-body');
    await send('/progress');
    await expect(feed).toContainText('выполнено '+done+' · в работе 0 · готовы 0');
    const projects=resolve(home,'projects');
    const db=new DatabaseSync(resolve(projects,readdirSync(projects)[0],'journal.db'),{readOnly:true});
    try{
      const rows=db.prepare('SELECT id,state,version,lease_epoch FROM work_items ORDER BY id').all();
      expect(rows.length).toBe(200);
      const cancelled=skip?[101,180,181,182,200]:[];
      const changes=db.prepare("SELECT payload FROM events WHERE actor='user' AND instr(payload,'read_plan')>0").all();
      expect(changes).toHaveLength(1);
      expect(JSON.parse(changes[0].payload).read_plan).toEqual({from:1,to:2,
        kept:rows.slice(0,100).map(r=>r.id),
        pending:rows.slice(100).filter((_,i)=>!cancelled.includes(101+i)).map(r=>r.id),
        cancelled:cancelled.map(n=>rows[n-1].id)});
      for (const [i,r] of rows.entries()){
        if(cancelled.includes(i+1)) {
          expect(r).toMatchObject({state:'draft',lease_epoch:0});
        }else{
          expect(r).toMatchObject({state:'done',lease_epoch:1,version:rows[0].version+(i<100?0:2)});
        }
      }
      expect(db.prepare('SELECT count(*) n FROM events WHERE instr(payload,?)>0').get('private-body').n).toBe(0);
    }finally{db.close();}
    expect(requests).toBe(0);
  });
});
