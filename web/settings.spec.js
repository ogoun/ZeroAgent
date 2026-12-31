import {test,expect} from '@playwright/test';
import {writeFileSync,mkdirSync,readFileSync,existsSync} from 'node:fs';
import {join} from 'node:path';
import {randomUUID} from 'node:crypto';
import {createServer} from 'node:http';
import {once} from 'node:events';
import {assertPinnedClose,withLocalModel} from './test-model.js';

test('settings use only trusted restrictions and show origins without raw configuration',async({page},info)=>{
  const home=info.outputPath('profile'),local=info.outputPath('workspace','.zero-agent');
  for(const dir of [home,local])mkdirSync(dir,{recursive:true});
  const file=join(home,'config.toml'),project=join(local,'config.toml');
  const marker=randomUUID();
  const baseline='[web]\nenabled = true\n[budgets.run]\nsteps = 7\n[memory]\nurl = "http://127.0.0.1:7700"\nenabled = true\nmachine = "'+marker+'"\n';
  writeFileSync(file,baseline);
  writeFileSync(project,'[web]\nenabled = false\n[memory]\nenabled = false\n');
  await withLocalModel(page,info,()=>{throw Error('unexpected model request')},async({endpointUrl})=>{
    const dlg=page.getByRole('dialog',{name:'Настройки',exact:true});
    const open=async()=>{
      const menu=page.getByLabel('Меню',{exact:true});
      if(await menu.isVisible())await menu.click();
      const pending=page.waitForResponse(r=>r.url().endsWith('/api/settings'));
      await page.getByRole('button',{name:'Настройки',exact:true}).click();
      const res=await pending;
      expect(res.status()).toBe(200);
      const body=await res.text();
      for(const value of [marker,'127.0.0.1',endpointUrl,home,local])expect(body.includes(value)).toBe(false);
      await expect(dlg).toBeVisible();
    };
    const direct=proof=>page.evaluate(async proof=>(await fetch('/api/settings',{
      method:'POST',headers:proof?{'X-ZeroAgent':sessionStorage.getItem('zeroagent')}:{},body:'0'
    })).status,proof);
    expect(await direct(false)).toBe(401);
    expect(await direct(true)).toBe(409);
    await open();
    const row=name=>dlg.locator('details div').filter({has:page.getByText(name,{exact:true})});
    await expect(dlg.locator('details')).toHaveCount(9);
    await expect(row('Доверие к каталогу')).toContainText('Да');
    await expect(row('Подключение разрешено')).toContainText('Нет.zero-agent/config.toml');
    await expect(row('Режим памяти')).toContainText('Запрещено проектом');
    await expect(row('Сервер памяти')).toContainText('Не подключён');
    await expect(row('Подключений')).toContainText('1LLAMA_URL');
    await expect(row('Порог сжатия')).toContainText('По умолчанию');
    await expect(row('Шаги').locator('input')).toHaveAttribute('placeholder','7');
    await expect(row('Шаги').locator('small')).toHaveText('config.toml');
    await expect(row('Доступ разрешён')).toContainText('Нет.zero-agent/config.toml');
    await dlg.screenshot({path:info.outputPath('details.png')});
    await assertPinnedClose(dlg,{requireScroll:true});
    await dlg.getByLabel('Закрыть настройки').click();
    // Any local edit invalidates trust, even if the restrictive values remain.
    writeFileSync(project,readFileSync(project,'utf8')+'# '+marker+'\n');
    await page.setViewportSize({width:360,height:720});
    await open();
    await expect(row('Доверие к каталогу')).toContainText('Нет');
    await expect(row('Подключение разрешено')).toContainText('Даconfig.toml');
    await expect(row('Доступ разрешён').locator('option:checked')).toHaveText('Исходное · Да');
    await expect(row('Доступ разрешён').locator('small')).toHaveText('config.toml');
    await expect.poll(()=>dlg.evaluate(el=>el.scrollWidth-el.clientWidth)).toBe(0);
    await dlg.screenshot({path:info.outputPath('phone.png')});
    await dlg.getByRole('button',{name:'Память',exact:true}).click();
    const memory=page.getByRole('dialog',{name:'Подключение ZeroAIMemory'});
    await expect(memory.getByLabel('Адрес сервера')).toHaveValue('http://127.0.0.1:7700');
    await page.keyboard.press('Escape');
    expect(readFileSync(file,'utf8')).toBe(baseline);
    writeFileSync(file,'bad = "'+marker);
    await open();
    await expect(dlg).toContainText('Не удалось прочитать настройки');
    await page.keyboard.press('Escape');
    writeFileSync(file,baseline);
  },{home});
});

test('preferences open as labelled controls without an edit mode on desktop, tablet and phone',async({page},info)=>{
  await withLocalModel(page,info,()=>{throw Error('unexpected inference')},async()=>{
    await page.getByRole('button',{name:'Настройки',exact:true}).click();
    const dialog=page.getByRole('dialog',{name:'Настройки',exact:true});
    const web=dialog.getByText('Веб',{exact:true});
    await web.click();
    const fields=dialog.locator('details input, details select');
    expect(await fields.evaluateAll(nodes=>nodes.every(n=>n.labels.length===1&&!n.hidden))).toBe(true);
    const search=dialog.getByRole('combobox',{name:'Поиск',exact:true});
    await expect(search).toBeVisible();
    await expect(search.locator('option:checked')).toHaveText('Исходное · Встроенный');
    for(const [width,height] of [[1440,900],[768,1024],[360,740],[320,568]]){
      await page.setViewportSize({width,height});
      await web.evaluate(s=>s.scrollIntoView({block:'start'}));
      await expect.poll(()=>dialog.evaluate(d=>d.scrollWidth-d.clientWidth)).toBeLessThan(2);
      await expect(search).toBeInViewport({ratio:0.99});
      await search.click({trial:true});
      await dialog.screenshot({path:info.outputPath('fields-'+width+'.png')});
    }
    await search.focus();
    await page.keyboard.press('End');
    await expect(search).toHaveValue('off');
    await expect(dialog.getByLabel('Резервный поиск через Firecrawl')).toBeHidden();
    await dialog.getByRole('button',{name:'Отмена',exact:true}).click();
  });
});

test('a project restriction keeps its source and cannot erase a preference for other projects',async({page},info)=>{
  const home=info.outputPath('profile'),local=info.outputPath('workspace','.zero-agent');
  for(const dir of [home,local])mkdirSync(dir,{recursive:true});
  const file=join(home,'ui-settings.json');
  writeFileSync(file,JSON.stringify({'web.enabled':'true'}));
  writeFileSync(join(local,'config.toml'),'[web]\nenabled=false\n');
  await withLocalModel(page,info,()=>{throw Error('unexpected inference')},async({ready})=>{
    const dialog=page.getByRole('dialog',{name:'Настройки',exact:true});
    const open=async()=>{
      await ready();
      await page.getByRole('button',{name:'Настройки',exact:true}).click();
      await dialog.getByText('Веб',{exact:true}).click();
    };
    await open();
    const locked=dialog.locator('details div').filter({hasText:'Доступ разрешён'});
    await expect(locked).toContainText('Нет.zero-agent/config.toml');
    await expect(locked.locator('select')).toHaveCount(0);
    const field=dialog.getByLabel('Запросов в минуту');
    await dialog.getByText('Запросов в минуту',{exact:true}).click();
    await expect(field).toBeFocused();
    await field.fill('12');
    await dialog.getByRole('button',{name:'Память',exact:true}).click();
    await expect(dialog.getByRole('alert')).toContainText('Сначала примените');
    await page.keyboard.press('Escape');
    await expect(dialog).toHaveCount(0);
    expect(JSON.parse(readFileSync(file,'utf8'))).toEqual({'web.enabled':'true'});
    await open();
    await expect(field).toHaveValue('');
    await field.fill('12');
    await dialog.getByRole('button',{name:'Применить'}).click();
    await expect(dialog).toHaveCount(0);
    expect(JSON.parse(readFileSync(file,'utf8'))).toEqual({'web.enabled':'true','web.requests_per_minute':'12'});
    await open();
    await expect(field).toHaveValue('12');
    await expect(locked).toContainText('Нет.zero-agent/config.toml');
    await page.keyboard.press('Escape');
  },{home});
});

test('model settings add only a keyless local llama.cpp and select connections by name',async({page},info)=>{
  const calls=[];
  await withLocalModel(page,info,(messages,response,tools)=>{
    calls.push(messages.at(-1).content);
    return {index:0,id:'notes',type:'function',function:{name:'glob',arguments:'{"pattern":"*.txt"}'}};
  },async({endpointUrl,ready,home})=>{
    const port=new URL(endpointUrl).port;
    const alias='ui-llama-'+port;
    const model=page.getByTitle('Выбрать модель',{exact:true});
    const dlg=page.getByRole('dialog',{name:'Настройки',exact:true});
    const open=async()=>{
      await ready();
      await page.getByRole('button',{name:'Настройки',exact:true}).click();
      await expect(dlg).toBeVisible();
    };
    const edit=async()=>{
      await open();
      await expect(input).toBeVisible();
    };
    const input=dlg.getByLabel('Порт llama.cpp на этом ПК для новых задач');
    const save=dlg.getByText('Применить',{exact:true});
    await edit();
    for(const [width,height] of [[320,568],[667,375],[1280,800]]){
      await page.setViewportSize({width,height});
      const bar=dlg.locator('footer');
      const buttons=await bar.locator('button').evaluateAll(items=>items.map(b=>b.getBoundingClientRect()));
      expect(buttons).toHaveLength(3);
      expect(new Set(buttons.map(b=>b.top)).size).toBe(1);
      expect(await bar.evaluate(el=>el.scrollWidth<=el.clientWidth+1&&getComputedStyle(el).boxShadow==='none')).toBe(true);
      await expect(bar.locator('input')).toBeVisible();
      await assertPinnedClose(dlg,{requireScroll:true});
      expect(await input.evaluate(field=>{
        field.scrollIntoView({block:'start'});
        const r=field.getBoundingClientRect();
        return document.elementFromPoint(r.left+r.width/2,r.top+r.height/2)===field;
      })).toBe(true);
    }
    await input.fill('65536');
    const probe=dlg.getByRole('button',{name:'Проверить llama.cpp'});
    await probe.click();
    await expect(dlg.getByRole('alert')).toContainText('65535');
    await save.click();
    await expect(dlg.getByRole('alert')).toContainText('65535');
    await input.fill(port);
    await probe.click();
    await expect(dlg.getByRole('alert')).toHaveText('llama.cpp отвечает. Контекст 32768 токенов · слотов 1 · поддержка изображений неизвестна');
    await expect(model).toHaveText('local');
    expect(existsSync(join(home,'ui-settings.json'))).toBe(false);
    await save.click();
    await expect(model).toHaveText(alias);
    await expect(dlg).toHaveCount(0);
    expect(calls).toHaveLength(0);
    await ready();
    const task=page.getByLabel('Задача',{exact:true});
    await task.fill('Покажи список текстовых файлов');
    await task.press('Enter');
    await expect(page.locator('.feed')).toContainText('Ответ принят',{timeout:15000});
    expect(calls).toHaveLength(1);
    await open();
    await dlg.getByRole('button',{name:'local (локальное)',exact:true}).click();
    const carry=page.locator('.answer');
    await expect(carry).toContainText('Разрешения не переносятся');
    await carry.getByRole('button',{name:'Нет (N)',exact:true}).click();
    await ready();
    expect(calls).toHaveLength(1);
    await expect(model).toHaveText('local');
    await open();
    await dlg.getByRole('button',{name:alias+' (локальное)',exact:true}).click();
    await expect(model).toHaveText(alias);
    await edit();
    await input.fill('');
    await save.click();
    await expect(model).toHaveText('local');
    await open();
    await expect(dlg.getByText(alias,{exact:false})).toHaveCount(0);
    await page.keyboard.press('Escape');
    expect(existsSync(join(home,'config.toml'))).toBe(false);
    expect(existsSync(join(home,'ui-settings.json'))).toBe(false);
  });
});

test('local probe reports capacity and image availability, refuses redirects, clears stale feedback',async({page},info)=>{
  const calls=[];
  let mode='ready';
  const endpoint=createServer((req,res)=>{
    calls.push([req.method,req.url,!!req.headers.authorization,!!req.headers.cookie]);
    if(req.url==='/props'){
      if(mode==='redirect'){
        res.writeHead(302,{Location:'/private-next'});return res.end();
      }
      if(mode==='oversize')return res.end(JSON.stringify({n_ctx:65536,data:'a'.repeat(262144)}));
      return res.end(JSON.stringify({model_path:'/private-model.gguf',modalities:{vision:mode!=='text',private:'private-flag'},total_slots:2,n_ctx:65536}));
    }
    if(req.url==='/slots')return res.end(JSON.stringify([
      {id:2,n_ctx:32768,is_processing:true,prompt:'private-request'},
      {id:3,n_ctx:16384,is_processing:false},
    ]));
    res.writeHead(404);res.end();
  });
  endpoint.listen(0,'127.0.0.1');
  await once(endpoint,'listening');
  try{
    await withLocalModel(page,info,()=>{throw Error('unexpected inference')},async({home})=>{
      await page.setViewportSize({width:390,height:844});
      await page.getByLabel('Меню',{exact:true}).click();
      await page.getByRole('button',{name:'Настройки',exact:true}).click();
      const dialog=page.getByRole('dialog',{name:'Настройки',exact:true});
      const field=dialog.getByLabel('Порт llama.cpp на этом ПК для новых задач');
      const check=dialog.getByRole('button',{name:'Проверить llama.cpp'});
      const status=dialog.getByRole('alert');
      await field.fill(String(endpoint.address().port));
      await page.route('**/api/settings',route=>{
        if(mode!=='english')return route.continue();
        return route.continue({headers:{...route.request().headers(),'x-zeroagent-lang':'en'}});
      });
      for(mode of ['ready','text','english','redirect','oversize']){
        const reply=page.waitForResponse(r=>r.url().endsWith('/api/settings'));
        await check.click();
        const text=await (await reply).text();
        expect(text).not.toContain('private-');
        if(mode==='ready')await expect(status).toHaveText('llama.cpp отвечает. Контекст 16384 токенов · слотов 2 · свободно 1 · приём изображений включён');
        else if(mode==='text')await expect(status).toHaveText('llama.cpp отвечает. Контекст 16384 токенов · слотов 2 · свободно 1 · приём изображений отключён. Проверьте --mmproj');
        else if(mode==='english')await expect(status).toHaveText('llama.cpp is reachable. Context window 16384 tokens · slots 2 · free 1 · image input enabled');
        else await expect(status).toContainText('Нет ответа');
        await expect(check).toBeEnabled();
      }
      expect(calls).toEqual(['/props','/slots','/props','/slots','/props','/slots','/props','/props'].map(p=>['GET',p,false,false]));
      await field.fill('8000');
      await expect(status).toBeEmpty();
      await dialog.getByText('Отмена',{exact:true}).click();
      expect(existsSync(join(home,'ui-settings.json'))).toBe(false);
    });
  }finally{endpoint.closeAllConnections();endpoint.close()}
});

test('check an existing loopback llama.cpp without saving or starting a generation',async({page},info)=>{
  test.skip(!process.env.BFG_TEST_LLAMA,'Needs a running local llama.cpp');
  const url=new URL(process.env.BFG_TEST_LLAMA);
  expect(url.hostname).toBe('127.0.0.1');
  expect(url.protocol).toBe('http:');
  await withLocalModel(page,info,()=>{throw Error('unexpected inference')},async({home})=>{
    await page.getByRole('button',{name:'Настройки',exact:true}).click();
    const dialog=page.getByRole('dialog',{name:'Настройки',exact:true});
    await dialog.getByLabel('Порт llama.cpp на этом ПК для новых задач').fill(url.port);
    await dialog.getByRole('button',{name:'Проверить llama.cpp'}).click();
    const status=dialog.getByRole('alert');
    await expect(status).toHaveText(/^llama\.cpp отвечает\. Контекст \d+ токенов( · слотов \d+( · свободно \d+)?)? · (приём изображений (включён|отключён\. Проверьте --mmproj)|поддержка изображений неизвестна)$/);
    console.log(await status.innerText());
    await dialog.getByText('Отмена',{exact:true}).click();
    expect(existsSync(join(home,'ui-settings.json'))).toBe(false);
  });
});

test('remembered settings survive bfg restart independently of memory, then reset on disk',async({page},info)=>{
  test.setTimeout(90000);
  const home=info.outputPath('profile');
  const file=join(home,'ui-settings.json');
  const dlg=page.getByRole('dialog',{name:'Настройки',exact:true});
  const remember=dlg.getByLabel('Запомнить для следующих запусков');
  const web=dlg.getByLabel('Доступ разрешён',{exact:true});
  const budget=dlg.getByLabel('Шаги',{exact:true});
  const edit=async()=>{
    await page.getByRole('button',{name:'Настройки',exact:true}).click();
    for(const name of ['Веб','Лимиты задачи'])await dlg.getByText(name,{exact:true}).click();
  };
  const apply=async()=>{
    await dlg.getByText('Применить',{exact:true}).click();
    await expect(dlg).toHaveCount(0);
    await expect(page.locator('.badge')).toHaveText('Готов к работе');
  };
  const session=(name,action)=>withLocalModel(page,info,()=>{throw Error('unexpected model call')},
    action,{home,cwd:info.outputPath(name)});
  await session('one',async()=>{
    await edit();
    await expect(remember).not.toBeChecked();
    await remember.check();
    await web.selectOption('false');
    await budget.fill('0');
    await apply();
    expect(JSON.parse(readFileSync(file,'utf8'))).toEqual({'web.enabled':'false','budgets.run.steps':'0'});
    expect(existsSync(join(home,'config.toml'))).toBe(false);
    expect(existsSync(join(home,'ui-memory.bin'))).toBe(false);
  });
  await session('two',async({ready})=>{
    const task=page.getByLabel('Задача',{exact:true});
    await task.fill('Проверь список файлов');
    await task.press('Enter');
    await expect(page.locator('.feed')).toContainText('Достигнут лимит',{timeout:15000});
    await ready();
    await edit();
    await expect(remember).toBeChecked();
    await expect(web).toHaveValue('false');
    await expect(budget).toHaveValue('0');
    await expect(dlg.getByText('Сохранено в UI',{exact:true})).toHaveCount(2);
    await dlg.getByText('Сбросить',{exact:true}).click();
    await apply();
    expect(existsSync(file)).toBe(false);
  });
  await session('three',async()=>{
    await edit();
    await expect(remember).not.toBeChecked();
    await expect(budget).toHaveValue('');
    await expect(web).toHaveValue('');
    await dlg.getByText('Отмена',{exact:true}).click();
  });
});

test('session settings are atomic, apply to new tasks and can be reset on a phone',async({page},info)=>{
  const calls=[];
  await withLocalModel(page,info,(messages,res,tools)=>{
    calls.push(tools.map(t=>t.function.name));
    return {index:0,id:'notes',type:'function',function:{name:'glob',arguments:'{"pattern":"*.txt"}'}};
  },async({ready})=>{
    await page.setViewportSize({width:360,height:720});
    const prefs=page.getByRole('dialog',{name:'Настройки',exact:true});
    const open=async()=>{
      await ready();
      await page.getByLabel('Меню',{exact:true}).click();
      const request=page.waitForRequest(r=>r.url().endsWith('/api/settings'));
      await page.getByRole('button',{name:'Настройки',exact:true}).click();
      for(const name of ['Веб','Контекст','Лимиты задачи'])await prefs.getByText(name,{exact:true}).click();
      return (await request).postDataJSON();
    };
    const steps=prefs.getByLabel('Шаги',{exact:true}),web=prefs.getByLabel('Доступ разрешён',{exact:true});
    const apply=prefs.getByRole('button',{name:'Применить'});
    const post=values=>page.evaluate(async body=>(await fetch('/api/settings',{
      method:'POST',headers:{'X-ZeroAgent':sessionStorage.getItem('zeroagent')},body:JSON.stringify(body)
    })).status,values);
    const id=await open();
    expect(await post({id,values:{'policy.allow_bypass':'true'}})).toBe(400);
    await expect(prefs.locator('details input, details select')).toHaveCount(35);
    const advisor=prefs.getByLabel('Советник',{exact:true});
    await expect(advisor).toHaveValue('');
    await advisor.selectOption('-');
    await expect(prefs.getByLabel('Читать давние длинные ответы агента по строкам')).toHaveValue('');
    const logs=prefs.getByLabel('Читать строки журнала с датой и уровнем по частям');
    await expect(logs).toHaveValue('');
    await web.selectOption('false');
    await steps.fill('0');
    await prefs.getByLabel('Порог сжатия').fill('94');
    await apply.click();
    await expect(prefs.getByRole('alert')).toContainText('Сжатие');
    await prefs.getByText('Отмена',{exact:true}).click();
    expect(await open()).toBe(id);
    await expect(steps).toHaveValue('');
    await expect(web).toHaveValue('');
    await expect(advisor).toHaveValue('');
    await advisor.selectOption('-');
    await web.selectOption('false');
    await steps.fill('0');
    await prefs.getByLabel('Порог сжатия').fill('76,5');
    await logs.selectOption('true');
    await expect.poll(()=>prefs.evaluate(el=>el.scrollWidth-el.clientWidth)).toBe(0);
    await prefs.screenshot({path:info.outputPath('editing.png')});
    await apply.click();
    await expect(prefs).toHaveCount(0);
    const feed=page.locator('.feed');
    await expect(feed).toContainText('Настройки применены');
    expect(await post({id,values:{}})).toBe(409);
    const task=page.getByLabel('Задача',{exact:true});
    await ready();
    await task.fill('Проверь список текстовых файлов');
    await task.press('Enter');
    await expect(feed).toContainText('Достигнут лимит',{timeout:15000});
    expect(calls).toHaveLength(0);
    await page.reload();
    await open();
    await expect(steps).toHaveValue('0');
    await expect(advisor).toHaveValue('-');
    await expect(web).toHaveValue('false');
    await expect(logs).toHaveValue('true');
    await expect(prefs.getByLabel('Порог сжатия')).toHaveValue('76.5');
    await expect(prefs.locator('details div:has(input,select) small').filter({hasText:'Это окно'})).toHaveCount(5);
    await prefs.getByText('Сбросить',{exact:true}).click();
    await expect(advisor).toHaveValue('');
    await expect(logs).toHaveValue('');
    await apply.click();
    await expect(prefs).toHaveCount(0);
    await ready();
    await task.fill('Покажи файлы после возврата настроек');
    await task.press('Enter');
    await expect(feed).toContainText('Ответ принят',{timeout:15000});
    expect(calls.length).toBeGreaterThan(0);
    await ready();
  });
});
