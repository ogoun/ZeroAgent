import {DatabaseSync} from 'node:sqlite';
import {mkdirSync,readdirSync,writeFileSync} from 'node:fs';
import {createServer} from 'node:http';
import {once} from 'node:events';
import {resolve} from 'node:path';
import {test,expect} from '@playwright/test';
import {withLocalModel} from './test-model.js';

for(const enabled of [true,false])test('general chat web search enabled='+enabled,async({page},info)=>{
  const home=info.outputPath('profile'), calls=[], queries=[];
  const search=createServer((req,res)=>{
    queries.push(new URL(req.url,'http://localhost').searchParams.get('q'));
    res.writeHead(200,{'Content-Type':'application/json'});
    res.end(JSON.stringify({results:[{title:'Fixture weekly',url:'https://example.org/news',content:'News marker 4179'}]}));
  });
  search.listen(0,'127.0.0.1');
  await once(search,'listening');
  try{
    mkdirSync(home,{recursive:true});
    writeFileSync(resolve(home,'config.toml'),'[web]\nenabled='+enabled+'\n[web.search]\nprovider="searxng"\nurl="http://127.0.0.1:'+search.address().port+'/search"\n',{mode:0o600});
    await withLocalModel(page,info,(messages,response,tools)=>{
      calls.push({messages,tools});
      if(enabled&&calls.length===1)return {index:0,id:'news',type:'function',
        function:{name:'web_search',arguments:JSON.stringify({query:'public releases'})}};
      response.writeHead(200,{'Content-Type':'text/event-stream'});
      for(const [delta,finish_reason] of [[{role:'assistant',content:'Ответ готов'},null],[{},'stop']])
        response.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
      response.end('data: [DONE]\n\n');
    },async({ready})=>{
      const field=page.getByLabel('Задача',{exact:true});
      await field.fill('/chat');
      await field.press('Enter');
      await expect(page.locator('.path strong')).toHaveText('Общий разговор');
      await ready();
      await field.fill('Какие открытые модели вышли за последнюю неделю?');
      await field.press('Enter');
      await expect(page.locator('.feed')).toContainText('Ответ готов');
      await ready();
      expect(calls.at(-1).tools??[]).toEqual([]);
      if(enabled){
        expect(calls[0].tools.map(t=>t.function.name)).toEqual(['web_search']);
        expect(calls[0].tools[0].function.description).not.toMatch(/web_fetch|Firecrawl/);
        const result=calls.at(-1).messages.at(-1);
        expect(result.role).toBe('tool');
        expect(result.content).toContain('News marker 4179');
        expect(result.content).toContain('https://example.org/news');
      }else expect(calls[0].messages[0].content).toContain('no tools');
      expect(queries).toEqual(enabled?['public releases']:[]);
    },{home,script:true});
  }finally{search.close()}
});

test('general chat knows its host across turns without project tools or project data',async({page},info)=>{
  const calls=[];
  await withLocalModel(page,info,(messages,response,tools)=>{
    calls.push({messages,tools});
    response.writeHead(200,{'Content-Type':'text/event-stream'});
    for(const [delta,finish_reason] of [[{role:'assistant',content:'Ответ '+calls.length},null],[{},'stop']])
      response.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
    response.end('data: [DONE]\n\n');
  },async({ready,cwd,home,endpointUrl})=>{
    const field=page.getByLabel('Задача',{exact:true});
    const send=async text=>{
      await field.fill(text);
      await field.press('Enter');
      await expect(field).toHaveValue('');
    };
    await send('/chat');
    await expect(page.locator('.path strong')).toHaveText('Общий разговор');
    await ready();
    for(const text of ['Вопрос один','Что за агент?', '/new','Другой вопрос']){
      const count=calls.length;
      await send(text);
      if(text==='/new')await expect(page.locator('.feed')).toContainText('Общий разговор очищен');
      else await expect.poll(()=>calls.length).toBe(count+1);
      await ready();
    }
    const system=calls[0].messages[0];
    expect(system.role).toBe('system');
    expect(system.content).toMatch(/ZeroAgent \(bfg\) version \d+\.\d+\.\d+/);
    for(const item of ['ZeroAIMemory','Operator','Relay','/back','web_search'])expect(system.content).toContain(item);
    for(const {messages,tools} of calls){
      expect(messages.filter(m=>m.role==='system')).toEqual([system]);
      expect(tools.map(t=>t.function.name)).toEqual(['web_search']);
      expect(tools[0].function.description).toContain('Firecrawl');
      expect(tools[0].function.description).not.toContain('web_fetch');
      for(const value of [home,cwd,endpointUrl])expect(messages.map(m=>m.content).join(' ')).not.toContain(value);
    }
    expect(calls[1].messages.slice(1).map(m=>[m.role,m.content])).toEqual([
      ['user','Вопрос один'],['assistant','Ответ 1'],['user','Что за агент?'],
    ]);
    expect(calls[2].messages.slice(1).map(m=>m.content)).toEqual(['Другой вопрос']);
  },{trusted:null});
});

test('model picker checks llama.cpp on demand and preserves the draft and history on escape',async({page},info)=>{
  let requests=0;
  await withLocalModel(page,info,(_,response)=>{requests++;response.writeHead(500).end()},async({ready,endpointUrl})=>{
    await page.setViewportSize({width:390,height:844});
    const model=page.getByTitle('Выбрать модель',{exact:true}),input=page.getByLabel('Задача',{exact:true});
    const dialog=page.getByRole('dialog',{name:'Выбор модели',exact:true});
    const text='Задача пока не отправлена';
    await input.fill(text);
    const history=await page.locator('.feed').innerText();
    await model.click();
    await expect(dialog).toBeVisible();
    await expect(dialog).toContainText('local');
    await expect(dialog).toContainText('Локальное');
    await expect(dialog).toContainText('новый контекст');
    await expect(dialog).not.toContainText(endpointUrl);
    const current=dialog.getByRole('button',{name:'Выбрано'});
    await expect(current).toBeDisabled();
    await dialog.getByRole('button',{name:'Проверить llama.cpp'}).click();
    await expect(dialog).toContainText('32768 токенов');
    await expect(dialog).toContainText('поддержка изображений неизвестна');
    await expect(dialog).not.toContainText('/models/');
    expect(await dialog.evaluate(el=>el.scrollWidth<=el.clientWidth)).toBe(true);
    await page.screenshot({path:info.outputPath('model390.png')});
    await page.keyboard.press('Escape');
    await expect(dialog).toHaveCount(0);
    await expect(input).toHaveValue(text);
    await expect(model).toBeFocused();
    expect(await page.locator('.feed').innerText()).toBe(history);
    await model.click();
    await dialog.getByRole('button',{name:'Подключить llama.cpp'}).click();
    const settings=page.getByRole('dialog',{name:'Настройки',exact:true});
    const port=settings.getByLabel('Порт llama.cpp на этом ПК для новых задач');
    await expect(port).toBeFocused();
    const alias='ui-llama-'+new URL(endpointUrl).port;
    await port.fill(new URL(endpointUrl).port);
    await settings.getByRole('button',{name:'Применить'}).click();
    await expect(model).toHaveText(alias);
    await ready();
    await model.click();
    await dialog.getByRole('button',{name:'Выбрать local',exact:true}).click();
    await expect(model).toHaveText('local');
    await ready();
    await expect(input).toHaveValue(text);
    await input.clear();
    await input.fill('/chat');
    await input.press('Enter');
    await expect(page.getByRole('button',{name:'К проекту',exact:true})).toHaveCount(1);
    await ready();
    await model.click();
    await expect(dialog).toBeVisible();
    await expect(dialog.getByRole('button',{name:'Подключить llama.cpp'})).toHaveCount(0);
    await expect(dialog.getByRole('button',{name:'Проверить llama.cpp'})).toHaveCount(0);
    await page.keyboard.press('Escape');
    expect(requests).toBe(0);
  });
});

test('model picker checks an existing llama.cpp without submitting the draft',async({page},info)=>{
  test.skip(!process.env.BFG_TEST_LLAMA,'Needs a running local llama.cpp');
  await withLocalModel(page,info,()=>{throw Error('unexpected inference')},async()=>{
    const input=page.getByLabel('Задача',{exact:true});
    await input.fill('Не отправлять');
    await page.getByTitle('Выбрать модель',{exact:true}).click();
    const dialog=page.getByRole('dialog',{name:'Выбор модели'});
    await dialog.getByRole('button',{name:'Проверить llama.cpp'}).click();
    await expect(dialog.getByRole('status')).toHaveText(/^llama\.cpp отвечает\. Контекст \d+ токенов( · слотов \d+( · свободно \d+)?)? · (приём изображений (включён|отключён\. Проверьте --mmproj)|поддержка изображений неизвестна)$/);
    console.log(await dialog.getByRole('status').innerText());
    await page.keyboard.press('Escape');
    await expect(input).toHaveValue('Не отправлять');
    await input.clear();
  },{live:true});
});

test('picker reads the actual speed of an existing llama.cpp from local usage',async({page},info)=>{
  test.skip(!process.env.BFG_TEST_LLAMA,'Needs a running local llama.cpp');
  test.setTimeout(80000);
  await withLocalModel(page,info,()=>{throw Error('unexpected fixture call')},async({home,ready})=>{
    const draft=page.getByLabel('Задача',{exact:true});
    await draft.fill('Напиши одним предложением, что такое радуга. Без инструментов.');
    await draft.press('Enter');
    await expect(draft).toHaveValue('');
    await expect(page.locator('article.delta > div').last()).not.toBeEmpty({timeout:45000});
    await expect(page.locator('.badge')).toHaveText('Готов к работе',{timeout:45000});
    await ready();
    await draft.fill('Ещё один вопрос');
    const folder=resolve(home,'projects');
    const db=new DatabaseSync(resolve(folder,readdirSync(folder)[0],'journal.db'),{readOnly:true});
    try{
      const events=db.prepare("SELECT payload FROM events WHERE actor='model' AND kind='model.usage'").all();
      const samples=events.map(x=>JSON.parse(x.payload)).filter(x=>!x.kind&&x.endpoint==='local');
      expect(samples.length).toBeGreaterThan(0);
      const sum=f=>samples.reduce((a,s)=>a+f(s),0);
      const wait=sum(s=>s.ttft_ms),generate=sum(s=>s.duration_ms)-wait;
      expect(wait).toBeGreaterThan(0);
      expect(generate).toBeGreaterThan(0);
      const reply=page.waitForResponse(r=>r.url().endsWith('/api/settings')&&r.request().postDataJSON().connections);
      await page.getByTitle('Выбрать модель',{exact:true}).click();
      const timing=(await (await reply).json()).rows.find(x=>x.id==='local').timing;
      expect(timing.calls).toBe(samples.length);
      expect(timing.first).toBe(Math.floor(wait/samples.length));
      expect(timing.speed).toBeCloseTo(sum(s=>s.usage.output)*1000/generate,5);
      await expect(page.getByRole('dialog',{name:'Выбор модели'})).toContainText('ток/с');
      console.log('profile timing',JSON.stringify(timing));
      await page.keyboard.press('Escape');
      await expect(draft).toHaveValue('Ещё один вопрос');
      await draft.clear();
    }finally{db.close()}
  },{live:true});
});

test('picker reports measured profile timing from the latest project task only',async({page},info)=>{
  let requests=0;
  await withLocalModel(page,info,(_,response)=>{requests++;response.writeHead(500).end()},async({ready,home})=>{
    const folder=resolve(home,'projects');
    const db=new DatabaseSync(resolve(folder,readdirSync(folder)[0],'journal.db'));
    try{
      const ts='2026-01-02T03:04:05Z';
      const run=db.prepare("INSERT INTO runs(id,project_id,root_id,role,status,created_at,updated_at) VALUES(?,'sample',?,'top','done',?,?)");
      const event=db.prepare("INSERT INTO events(id,run_id,ts,actor,kind,schema_v,payload,tainted) VALUES(randomblob(16),?,?,'model','model.usage',1,?,?)");
      const usage=db.prepare("INSERT INTO usage(run_id,seq,model,input,cached,output,reasoning,ts) VALUES(?,?,?,10,7,3,0,?)");
      for(const i of [1,2]){
        const id=Buffer.alloc(16,i);
        run.run(id,id,ts,ts);
        const insert=(values={},name='local',tainted=0)=>{
          const body={endpoint:name,usage:{input:10,cached:7,output:3,reasoning:0},duration_ms:107,ttft_ms:7,output_tps:9999,...values};
          const {lastInsertRowid}=event.run(id,ts,JSON.stringify(body),tainted);
          usage.run(id,lastInsertRowid,name,ts);
          return lastInsertRowid;
        };
        if(i===1){insert({ttft_ms:32});continue}
        insert();
        insert({duration_ms:213,ttft_ms:13});
        insert({ttft_ms:31},'hidden-profile');
        insert({ttft_ms:32},'local',1);
        insert({ttft_ms:33,kind:'compact'});
        insert({ttft_ms:350});
        insert({ttft_ms:null});
        insert({ttft_ms:34,endpoint:'other'});
        insert({ttft_ms:35,usage:{input:10,cached:7,output:4,reasoning:0}});
        usage.run(id,insert({ttft_ms:36}),'local',ts);
      }
      await page.setViewportSize({width:390,height:844});
      await page.reload();await ready();
      const last=page.getByTitle('Выбрать модель',{exact:true});
      const popup=page.getByRole('dialog',{name:'Выбор модели',exact:true});
      const open=async()=>{
        const result=page.waitForResponse(r=>r.url().endsWith('/api/settings')&&r.request().postDataJSON().connections);
        await last.click();
        const raw=await (await result).text();
        for(const text of ['hidden-profile','other','9999',home])expect(raw).not.toContain(text);
        await expect(popup).toBeVisible();
        return JSON.parse(raw).rows.find(x=>x.id==='local');
      };
      expect((await open()).timing).toEqual({calls:2,first:10,speed:20});
      await expect(popup).toContainText('20 ток/с');
      await expect(popup).toContainText('до первого токена 10 мс');
      await page.screenshot({path:info.outputPath('modelTiming390.png')});
      await page.keyboard.press('Escape');
      const draft=page.getByLabel('Задача',{exact:true});
      await draft.fill('/chat');await draft.press('Enter');
      await expect(page.getByRole('button',{name:'К проекту',exact:true})).toHaveCount(1);
      await ready();
      expect((await open()).timing).toBeUndefined();
      await expect(popup).not.toContainText('ток/с');
      await page.keyboard.press('Escape');
      expect(requests).toBe(0);
    }finally{db.close()}
  });
});
