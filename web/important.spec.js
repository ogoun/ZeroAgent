import {test,expect} from '@playwright/test';
import {withLocalModel} from './test-model.js';
import {readFileSync,readdirSync} from 'node:fs';
import {DatabaseSync} from 'node:sqlite';
import {resolve} from 'node:path';

function answer(res,text){
  res.writeHead(200,{'Content-Type':'text/event-stream'});
  for(const [delta,finish_reason] of [[{role:'assistant',content:text},null],[{},'stop']])
    res.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
  res.end('data: [DONE]\n\n');
}
async function send(page,text){
  await page.getByLabel('Задача',{exact:true}).fill(text);
  await page.getByLabel('Отправить',{exact:true}).click();
}
test('ordinary replies keep unpriced calls compact and associated with the right answer',async({page},info)=>{
  let n=0;
  await withLocalModel(page,info,(_,response)=>answer(response,'Ответ номер '+(++n)),async({ready})=>{
    for(const i of [1,2]){
      await send(page,'Коротко ответь '+i);
      const card=page.locator('article.brief details').nth(i-1);
      await expect(card.locator('summary')).toContainText('Важно знать');
      await expect(card).toHaveJSProperty('open',false);
      await expect(page.locator('article.brief + article.delta').nth(i-1)).toContainText('Ответ номер '+i);
      await card.locator('summary').click();
      await expect(card).toContainText('Стоимость неизвестна');
      await expect(card).not.toContainText('0 USD');
      await ready();
    }
    await page.reload();
    await ready();
    await expect(page.locator('article.brief + article.delta')).toHaveCount(2);
    expect(n).toBe(2);
  });
});

test('editing automatically exposes verified activity above the answer on a phone',async({page},info)=>{
  let calls=0;
  await page.setViewportSize({width:390,height:844});
  await withLocalModel(page,info,()=>({index:0,id:'edit'+(++calls),type:'function',
    function:{name:'edit',arguments:JSON.stringify({path:'new.txt',old:'',new:'saved'})}}),
  async({ready,cwd})=>{
    await send(page,'Создай new.txt с текстом saved');
    const card=page.locator('article.brief details');
    await expect(card).toHaveJSProperty('open',true,{timeout:15000});
    await ready();
    expect(readFileSync(resolve(cwd,'new.txt'),'utf8')).toBe('saved');
    await expect(card).toContainText('Правки файлов · 1');
    await expect(card).toContainText('Контрольные точки · 1');
    await expect(card).not.toContainText('saved');
    await expect(page.locator('article.brief + article.delta')).toContainText('Ответ принят');
    expect(await card.evaluate(node=>node.scrollWidth<=node.clientWidth)).toBe(true);
    await page.screenshot({path:info.outputPath('important390.png')});
    const draft=page.getByLabel('Задача',{exact:true});
    await draft.fill('Ещё не отправлено');
    for(const [name,view] of [['Открыть файлы','files'],['Сравнить со снимком','checkpoints']]){
      await card.getByRole('button',{name}).click();
      const dialog=page.locator('dialog.explorer');
      await expect(dialog.locator('[data-tab='+view+']')).toHaveAttribute('aria-pressed','true');
      await page.keyboard.press('Escape');
      await expect(dialog).toHaveCount(0);
      await expect(draft).toHaveValue('Ещё не отправлено');
    }
    await draft.clear();
    await page.reload();
    await ready();
    await expect(card).toContainText('Правки файлов · 1');
    expect(calls).toBe(1);
  });
});

test('details follow each reply across reload, project only web hosts and preserve the draft',async({page},info)=>{
  let n=0;
  await page.setViewportSize({width:390,height:844});
  await withLocalModel(page,info,(_,response)=>answer(response,'Ответ номер '+(++n)),async({ready,home})=>{
    for(const i of [1,2]){
      await send(page,'Коротко ответь '+i);
      await expect(page.locator('article.brief')).toHaveCount(i);
      await ready();
    }
    const folder=resolve(home,'projects');
    const db=new DatabaseSync(resolve(folder,readdirSync(folder)[0],'journal.db'));
    try{
      const runs=db.prepare("SELECT id FROM runs WHERE parent_id IS NULL ORDER BY rowid").all();
      expect(runs).toHaveLength(2);
      const add=db.prepare("INSERT INTO events(id,run_id,ts,actor,kind,schema_v,payload,tainted) VALUES(randomblob(16),?,'2026-01-02T03:04:05Z',?,'web.request',?,?,?)");
      const recall=db.prepare("INSERT INTO events(id,run_id,ts,actor,kind,schema_v,payload,tainted) VALUES(randomblob(16),?,'2026-01-02T03:04:05Z','runtime','memory.recall',1,?,0)");
      const notice=db.prepare("INSERT INTO events(id,run_id,ts,actor,kind,schema_v,payload,tainted) VALUES(randomblob(16),?,'2026-01-02T03:04:05Z',?,'context.alert',?,?,?)");
      for(const [i,row] of runs.entries()){
        recall.run(row.id,JSON.stringify({event:'prompt',state:'hits',tokens:321+i,ms:17,text:'private'}));
        const denied={kind:'memory_client_denied',native_lookup:true,text:'private',tokens:98765};
        if(!i)notice.run(row.id,'runtime',1,JSON.stringify(denied),0);
        for(const [actor,schema,tainted] of [['runtime',1,1],['runtime',2,0],['tool',1,0]])
          notice.run(row.id,actor,schema,JSON.stringify(denied),tainted);
        notice.run(row.id,'runtime',1,JSON.stringify({...denied,kind:'private'}),0);
        for(const [actor,schema,tainted,host] of [['runtime',1,0,'server'+i],['tool',1,0,'private'],['runtime',2,0,'private'],['runtime',1,1,'private']])
          add.run(row.id,actor,schema,JSON.stringify({url:'https://'+host+'.test/private?query=private',tool:'web_fetch',outcome:'ok',status:200,bytes:37,ms:17,reason:'private'}),tainted);
      }
    }finally{db.close()}
    await page.reload();await ready();
    const draft=page.getByLabel('Задача',{exact:true}), dialog=page.getByRole('dialog',{name:'Детали задачи'});
    await draft.fill('Ещё не отправлено');
    const count=await page.locator('.feed article').count();
    for(const i of [0,1]){
      const card=page.locator('article.brief details').nth(i);
      await card.locator('summary').click();
      const response=page.waitForResponse(r=>r.url().endsWith('/api/settings'));
      await card.getByRole('button',{name:'Детали задачи'}).click();
      const raw=await (await response).text();
      expect(raw).not.toContain('private');
      await expect(dialog).toContainText('Стоимость неизвестна');
      await dialog.getByRole('button',{name:'Время'}).click();
      await expect(dialog).toContainText('Время модели');
      await dialog.getByRole('button',{name:'Память'}).click();
      await expect(dialog).toContainText('Подсказки памяти');
      await dialog.getByRole('button',{name:'История памяти'}).click();
      const history=page.getByRole('dialog',{name:'История памяти'});
      await expect(history).toContainText((321+i)+' ток.');
      await history.getByRole('button',{name:'Обновить'}).click();
      await expect(history.getByRole('button',{name:'Обновить'})).toBeEnabled();
      await expect(history).toContainText((321+i)+' ток.');
      await expect(history).not.toContainText((322-i)+' ток.');
      await expect(history.locator('article').filter({hasText:'Запуск zam заблокирован'})).toHaveCount(i?0:1);
      if(!i)await expect(history).toContainText('Встроенные поиск и чтение были доступны');
      await expect(history).not.toContainText('98765 ток.');
      await expect(history).not.toContainText('private');
      await page.keyboard.press('Escape');
      await expect(history).toHaveCount(0);
      await expect(dialog).toBeVisible();
      await dialog.getByRole('button',{name:'Сеть'}).click();
      await expect(dialog).toContainText('server'+i+'.test');
      await expect(dialog).not.toContainText('server'+(1-i)+'.test');
      await expect(dialog).toContainText('HTTP 200');
      await expect(dialog).toContainText('37 Б');
      expect(await dialog.evaluate(el=>el.clientWidth>=el.scrollWidth)).toBe(true);
      expect(await dialog.locator('nav button').evaluateAll(nodes=>new Set(nodes.map(b=>b.offsetTop)).size)).toBe(1);
      expect(await dialog.locator('article').evaluate(node=>node.clientWidth>=node.parentElement.clientWidth*0.9)).toBe(true);
      await page.screenshot({path:info.outputPath('details390.png')});
      await page.keyboard.press('Escape');
      await expect(dialog).toHaveCount(0);
      await expect(draft).toHaveValue('Ещё не отправлено');
    }
    expect(await page.locator('.feed article').count()).toBe(count);
    expect(n).toBe(2);
  });
});

test('memory history explains refusals in both languages and keeps retries separate',async({page},info)=>{
  let home;
  await withLocalModel(page,info,(_,response)=>{
    const folder=resolve(home,'projects');
    const db=new DatabaseSync(resolve(folder,readdirSync(folder)[0],'journal.db'));
    try{
      const {id}=db.prepare("SELECT id FROM runs WHERE parent_id IS NULL ORDER BY rowid DESC LIMIT 1").get();
      const add=db.prepare("INSERT INTO events(id,run_id,ts,actor,kind,schema_v,payload,tainted) VALUES(randomblob(16),?,'2026-01-02T03:04:05Z','tool','memory.tool',1,?,?)");
      for(const [outcome,refusal,tainted=0] of [
        ['refused','arguments'],['refused','access_or_reference'],['refused','private'],
        ['refused','timeout',1],['read','timeout']
      ])add.run(id,JSON.stringify({op:'read',outcome,refusal,message:'private'}),tainted);
    }finally{db.close()}
    answer(response,'Готово');
  },async(ctx)=>{
    home=ctx.home;
    await send(page,'Проверь страницу');
    await ctx.ready();
    const card=page.locator('article.brief details').first();
    if(!await card.evaluate(el=>el.open))await card.locator('summary').click();
    const history=page.getByRole('dialog',{name:'История памяти'});
    await page.setViewportSize({width:390,height:844});
    for(const en of [false,true]){
      if(en)await page.route('**/api/memory',route=>route.continue({headers:{...route.request().headers(),'x-zeroagent-lang':'en'}}));
      const request=page.waitForResponse(r=>r.url().endsWith('/api/memory'));
      await card.getByRole('button',{name:'История памяти'}).click();
      expect(await (await request).text()).not.toContain('private');
      await expect(history).toContainText(en?'Check the tool arguments':'Проверьте параметры инструмента');
      await expect(history).toContainText(en?'No access or invalid reference':'Нет доступа или неверная ссылка');
      await expect(history).not.toContainText(en?'Request timed out':'Истекло время ожидания');
      await expect(history.locator('article').filter({hasText:en?'Read complete':'Прочитано'})).toHaveCount(1);
      await expect(history.locator('article').filter({hasText:en?'Declined':'Отклонено'})).toHaveCount(3);
      expect(await history.evaluate(el=>el.scrollWidth<=el.clientWidth+1)).toBe(true);
      await page.keyboard.press('Escape');
      await expect(history).toHaveCount(0);
    }
  });
});

test('answer card distinguishes successful memory reads, empty recall and a failed connection',async({page},info)=>{
  let home,n=0;
  await withLocalModel(page,info,(_,response)=>{
    const folder=resolve(home,'projects');
    const db=new DatabaseSync(resolve(folder,readdirSync(folder)[0],'journal.db'));
    try{
      const {id}=db.prepare("SELECT id FROM runs WHERE parent_id IS NULL ORDER BY rowid DESC LIMIT 1").get();
      const add=db.prepare("INSERT INTO events(id,run_id,ts,actor,kind,schema_v,payload,tainted) VALUES(randomblob(16),?,'2026-01-02T03:04:05Z',?,?,1,?,?)");
      const event=(kind,data,actor='runtime',tainted=0)=>add.run(id,actor,'memory.'+kind,JSON.stringify({...data,text:'private'}),tainted);
      if(++n===1){
        event('connected',{level:'L2'});
        event('recall',{event:'prompt',state:'empty'});
        for(const op of ['search','read'])event('tool',{op,outcome:'read'},'tool');
        event('tool',{op:'read',outcome:'read'},'runtime');
        event('tool',{op:'read',outcome:'read'},'tool',1);
      }else event('unavailable',{reason:'unavailable'});
    }finally{db.close()}
    answer(response,'Ответ номер '+n);
  },async(ctx)=>{
    home=ctx.home;
    for(let i=0;i<2;i++){
      await send(page,'Ответь '+i);
      const card=page.locator('article.brief details').nth(i);
      await expect(card).toContainText(i?'Память · L0':'Память · L2');
      await ctx.ready();
      if(!i){
        await expect(card.locator('summary')).toContainText('Память · L2');
        await expect(card).toContainText('Поиск · 1');
        await expect(card).toContainText('Чтение · 1');
        await expect(card).toContainText('Подсказки с данными · 0 из 1');
        await card.locator('summary').click();
      }else{
        await expect(card).toHaveJSProperty('open',true);
        await expect(card.locator('summary')).toContainText('Память недоступна');
        await expect(card).toContainText('чтение было запрошено, но недоступно');
      }
      await expect(card).not.toContainText('private');
      await card.getByRole('button',{name:'История памяти'}).click();
      const history=page.getByRole('dialog',{name:'История памяти'});
      await expect(history).toContainText(i?'L0':'L2');
      await page.keyboard.press('Escape');
      await expect(history).toHaveCount(0);
    }
    expect(n).toBe(2);
  });
});

test('a structured partial result displays untrusted open issues as text',async({page},info)=>{
  const raw='<img src=x onerror=alert(1)> Уточните ветку';
  await withLocalModel(page,info,(_,response)=>answer(response,'Готов черновик'),async({ready})=>{
    await send(page,'Подготовь черновик');
    const card=page.locator('article.brief details');
    await expect(card.locator('summary')).toContainText('Важно знать');
    await ready();
    // The top-level chat model has no finish tool. Isolate the browser renderer
    // for structured outcomes. Rust tests cover the corresponding projection.
    await card.evaluate((node,raw)=>window.feedCard(node,{kind:'brief',text:JSON.stringify({
      status:'partial',issues:[raw],rest:2,facts:{cost:{requests:3,metered:2,known_usd:0.03,unpriced:1,input:14,output:29},
      commands:1,grants:1,approvals:1,limits:1,errors:1}
    })}),raw);
    await expect(card).toHaveJSProperty('open',true);
    for(const text of ['Выполнено частично',raw,'Ещё пунктов · 2','Известная часть · 0,03 USD',
      'Выданные права · 1','Одобрения · 1','Срабатывания лимита · 1','Ошибки инструментов · 1',
      'Восстановление файлов не отменяет внешние действия.'])await expect(card).toContainText(text);
    await expect(card.locator('img')).toHaveCount(0);
    await expect(page.locator('article.brief + article.delta')).toContainText('Готов черновик');
  });
});
