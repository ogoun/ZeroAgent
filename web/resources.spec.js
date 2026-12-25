import {test, expect} from '@playwright/test';
import {withLocalModel} from './test-model.js';

test('resources show local samples, use the active queue and never send the draft',async({page},info)=>{
  await page.setViewportSize({width:390,height:844});
  let calls=0,release;
  await withLocalModel(page,info,(_,response)=>{
    calls++;
    response.writeHead(200,{'Content-Type':'text/event-stream'});
    const emit=(delta,finish_reason=null)=>response.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
    emit({role:'assistant',content:'Фрагмент'});
    release=()=>{emit({},'stop');response.end('data: [DONE]\n\n')};
  },async({ready})=>{
    const draft=page.getByLabel('Задача',{exact:true});
    const dialog=page.getByRole('dialog',{name:'Ресурсы',exact:true});
    async function open(){
      await page.getByLabel('Меню',{exact:true}).click();
      const response=page.waitForResponse(r=>r.url().endsWith('/api/settings')).catch(()=>null);
      await page.locator('nav button[title="/resources"]').click();
      await expect(dialog).toBeVisible();
      const result=await response;
      expect(result.status()).toBe(200);
      const data=await result.json();
      expect(JSON.stringify(data)).not.toMatch(/uuid|mount|127\.0\.0|http|endpoint|fixture|workspac|Маркер|[a-z]:\\|\/Users|\.toml|payload/i);
      await expect(dialog).toContainText('Процессор');
      await expect(dialog).toContainText('Оперативная память');
      await expect(dialog).toContainText('Видеокарта');
      expect(await dialog.evaluate(el=>el.scrollWidth<=el.clientWidth)).toBe(true);
      return {data,id:result.request().postDataJSON().id};
    }
    const post=body=>page.evaluate(async body=>(await fetch('/api/settings',{
      method:'POST',headers:{'X-ZeroAgent':sessionStorage.getItem('zeroagent')},body:JSON.stringify(body)
    })).status,body);
    await draft.fill('Маркер 765432');
    const before=await page.locator('.feed').innerText();
    const idle=await open();
    expect(idle.data.active).toBe(false);
    expect(idle.data.sample.ram.total).toBeGreaterThan(0);
    expect(idle.data.sample.cpu.cores).toBeGreaterThan(0);
    const ram=idle.data.sample.ram;
    await expect(dialog).toContainText('Занято '+Math.round(100*(1-ram.available/ram.total))+' %');
    await expect(dialog.getByRole('progressbar',{name:'Оперативная память'})).toBeVisible();
    expect(idle.data.groups).toEqual([]);
    expect(await post({id:idle.id,resources:true,path:'.'})).toBe(400);
    expect(await post({id:idle.id,resources:false})).toBe(400);
    await page.screenshot({path:info.outputPath('resources390.png')});
    await page.keyboard.press('Escape');
    await expect(dialog).toHaveCount(0);
    expect(await page.locator('.feed').innerText()).toBe(before);
    await expect(draft).toHaveValue('Маркер 765432');
    expect(calls).toBe(0);
    await page.getByLabel('Отправить',{exact:true}).click();
    await expect.poll(()=>calls).toBe(1);
    expect(await post({id:idle.id,resources:true})).toBe(409);
    const live=await open();
    expect(live.data.active).toBe(true);
    expect(live.data.groups.some(g=>g.active===1)).toBe(true);
    await expect(dialog).toContainText('Очередь модели');
    await expect(dialog).toContainText('Занято 1');
    const next=page.waitForResponse(r=>r.url().endsWith('/api/settings'));
    expect((await next).status()).toBe(200);
    release();
    await ready();
    expect(await post({id:live.id,resources:true})).toBe(409);
    await expect(dialog).toContainText('Замер остановлен');
    await page.keyboard.press('Escape');
    await expect(dialog).toHaveCount(0);
    expect(calls).toBe(1);
  },{script:true});
});

test('only explicit peer checks suggest available slots, with scope, expiry and no new requests',async({page},info)=>{
  await page.setViewportSize({width:390,height:844});
  const methods=[],names=['silver','amber','jade'];
  let calls=0,deny=false;
  await page.route('**/api/peers',route=>{
    const {method,peer,query}=route.request().postDataJSON();
    const action=query?.type||method;
    methods.push(action);
    const json={
      connect:{names,session:'local-test'},projects:{names:['docs']},events:{rows:[],after:'0'},
      resources:deny?{error:'Нет доступа'}:{resources:{
        model:'model-'+peer,worker_free:peer!=='amber',context_tokens:8192,
        slots:peer==='jade'?null:{total:2,free:1}
      }}
    }[action]||{};
    return route.fulfill({json});
  });
  await withLocalModel(page,info,(_,response)=>{calls++;response.writeHead(500).end()},async()=>{
    const draft=page.getByLabel('Задача',{exact:true});
    await draft.fill('Сохранить локально');
    const dialog=page.getByRole('dialog',{name:'Ресурсы',exact:true});
    const nodes=page.getByRole('dialog',{name:'Узлы ZeroAgent'});
    async function open(){
      await page.getByLabel('Меню',{exact:true}).click();
      await page.locator('nav button[title="/resources"]').click();
      await expect(dialog).toContainText('Процессор');
    }
    async function check(name,read=false){
      await nodes.getByLabel('Удалённый узел').selectOption(name);
      await nodes.getByLabel('Удалённый проект').selectOption('docs');
      if(read)await nodes.getByLabel('Задание узлу').selectOption('read_task');
      await nodes.getByRole('button',{name:'Проверить модель узла'}).click();
      await expect(nodes).toContainText('model-'+name);
    }
    await open();
    expect(methods).toEqual([]);
    await dialog.getByRole('button',{name:'Модели других агентов'}).click();
    for(const name of names)await check(name,name==='silver');
    await page.keyboard.press('Escape');
    await expect.poll(()=>methods.at(-1)).toBe('disconnect');
    const before=[...methods];
    await open();
    await expect(dialog.getByText('silver / docs · чтение')).toBeVisible();
    await expect(dialog).toContainText('amber / docs · вопрос');
    await expect(dialog).toContainText('исполнитель занят');
    await expect(dialog).toContainText('нет данных о слотах');
    await expect(dialog.getByText('Можно попробовать · silver',{exact:false})).toBeVisible();
    await expect(dialog).not.toContainText(/попробовать · (amber|jade)/);
    expect(await dialog.evaluate(el=>el.scrollWidth<=el.clientWidth)).toBe(true);
    await page.screenshot({path:info.outputPath('offers390.png')});
    await page.keyboard.press('Escape');
    await page.clock.setFixedTime(new Date(Date.now()+65000));
    await open();
    await expect(dialog).not.toContainText('model-silver');
    expect(methods).toEqual(before);
    await dialog.getByRole('button',{name:'Модели других агентов'}).click();
    await check('silver');
    deny=true;
    await nodes.getByRole('button',{name:'Проверить модель узла'}).click();
    await expect(nodes).toContainText('Нет доступа');
    await page.keyboard.press('Escape');
    await open();
    await expect(dialog).not.toContainText('model-silver');
    await page.keyboard.press('Escape');
    await expect(draft).toHaveValue('Сохранить локально');
    expect(calls).toBe(0);
    expect(methods.filter(m=>m==='resources')).toHaveLength(5);
  });
});
