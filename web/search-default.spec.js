import {test,expect} from '@playwright/test';
import {mkdirSync,readFileSync,writeFileSync} from 'node:fs';
import {withLocalModel} from './test-model.js';

function recordRequests(calls){
  return function reply(messages,res,tools){
    calls.push({messages,tools:tools??[]});
    res.writeHead(200,{'Content-Type':'text/event-stream'});
    for(const [delta,finish_reason] of [[{role:'assistant',content:'Ответ принят'},null],[{},'stop']])
      res.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
    res.end('data: [DONE]\n\n');
  };
}

// Observe what reaches the model before any tool call. This fixture never
// executes a search and does not rely on a live provider or a model decision.
for(const [profile,config,search,fetch] of [
  ['fresh','', 'native',true],
  ['explicit native','[web.search]\nprovider="native"', 'native',true],
  ['native without fallback','[web.search]\nprovider="native"\nfallback="off"', 'native',true],
  ['explicit DuckDuckGo','[web.search]\nprovider="duckduckgo"', 'duckduckgo',true],
  ['search off','[web.search]\nprovider="off"', null,true],
  ['web off','[web]\nenabled=false', null,false],
]){
  test('first model request exposes web tools according to the profile · '+profile,async({page},info)=>{
    if(config){
      mkdirSync(info.outputPath('profile'),{recursive:true});
      writeFileSync(info.outputPath('profile','config.toml'),config+'\n',{flag:'wx'});
    }
    const prompt='Найди в интернете документацию Python itertools и дай ссылку на неё.';
    const calls=[];
    const reply=recordRequests(calls);
    await withLocalModel(page,info,reply,async({ready})=>{
      await page.getByLabel('Задача',{exact:true}).fill(prompt);
      await page.getByLabel('Отправить',{exact:true}).click();
      await expect(page.locator('.feed')).toContainText('Ответ принят');
      await ready();
      expect(calls).toHaveLength(1);
      const {messages,tools}=calls[0];
      expect(JSON.stringify(messages)).toContain(prompt);
      const descriptions=tools.filter(t=>t.function.name==='web_search').map(t=>t.function.description);
      expect(tools.filter(t=>t.function.name==='web_fetch')).toHaveLength(fetch?1:0);
      expect(descriptions).toHaveLength(search?1:0);
      if(search){
        expect(descriptions[0]).toContain('web_fetch');
        expect(descriptions[0]).toContain('DuckDuckGo');
        expect(descriptions[0].includes('Firecrawl')).toBe(search==='native'&&!config.includes('fallback'));
        for(const provider of ['GitHub','Crossref'])
          expect(descriptions[0].includes(provider)).toBe(search==='native');
      }
    },{trusted:null});
  });
}

test('Web preferences persist across UI processes, change actual tools and restore the file',async({page},info)=>{
  test.setTimeout(90000);
  const home=info.outputPath('profile');
  mkdirSync(home,{recursive:true});
  const file=info.outputPath('profile','config.toml');
  const config='[web.search]\nurl="http://127.0.0.1:8080/private-search"\n';
  writeFileSync(file,config,{flag:'wx'});
  const calls=[];
  const dialog=page.getByRole('dialog',{name:'Настройки',exact:true});
  const field=name=>dialog.getByLabel(name,{exact:true});
  const search=field('Поиск');
  const robots=field('Учитывать robots.txt');
  const fallback=field('Резервный поиск через Firecrawl');
  const edit=async()=>{
    await page.getByRole('button',{name:'Настройки',exact:true}).click();
    await dialog.locator('summary').filter({hasText:/^Веб$/}).click();
    await expect(search).toBeVisible();
    await expect(search.locator('option').first()).toHaveText('Исходное · SearXNG');
    await expect(dialog).not.toContainText('private-search');
  };
  const apply=async()=>{
    await dialog.getByText('Применить',{exact:true}).click();
    await expect(dialog).toHaveCount(0);
    await expect(page.locator('.badge')).toHaveText('Готов к работе');
  };
  const session=(name,action)=>withLocalModel(page,info,recordRequests(calls),action,
    {home,cwd:info.outputPath(name),trusted:null});
  const query=async ready=>{
    const count=calls.length;
    await page.getByLabel('Задача',{exact:true}).fill('Найди в интернете документацию Python itertools.');
    await page.getByLabel('Отправить',{exact:true}).click();
    await expect(page.locator('.feed')).toContainText('Ответ принят');
    await ready();
    expect(calls).toHaveLength(count+1);
    const {tools}=calls.at(-1);
    expect(tools.some(t=>t.function.name==='web_fetch')).toBe(true);
    return tools.find(t=>t.function.name==='web_search')?.function.description;
  };
  await session('first',async({ready})=>{
    await edit();
    await expect(fallback).toBeHidden();
    await search.selectOption('native');
    await expect(fallback).toBeVisible();
    await fallback.selectOption('true');
    await field('Пакеты crates.io и npm').selectOption('true');
    await field('Индекс страниц проекта').selectOption('true');
    await robots.selectOption('false');
    await field('Запомнить для следующих запусков').check();
    await apply();
    const tools=await query(ready);
    for(const source of ['GitHub','Crossref','Firecrawl','npm:'])expect(tools).toContain(source);
  });
  await session('second',async({ready})=>{
    await edit();
    await expect(search).toHaveValue('native');
    await expect(robots).toHaveValue('false');
    await expect(fallback).toHaveValue('true');
    await search.selectOption('duckduckgo');
    await expect(fallback).toBeHidden();
    await robots.selectOption('true');
    await apply();
    const tools=await query(ready);
    expect(tools).toContain('DuckDuckGo');
    expect(tools).not.toMatch(/GitHub|Firecrawl|Crossref/);
  });
  await session('third',async({ready})=>{
    await edit();
    await expect(search).toHaveValue('duckduckgo');
    await expect(robots).toHaveValue('true');
    await search.selectOption('off');
    await apply();
    expect(await query(ready)).toBeUndefined();
    await edit();
    await dialog.getByText('Сбросить',{exact:true}).click();
    await expect(search).toHaveValue('');
    await expect(fallback).toBeHidden();
    await apply();
  });
  await session('original',async()=>{
    await edit();
    await expect(search).toHaveValue('');
    await expect(robots).toHaveValue('');
    await expect(search.locator('option:checked')).toHaveText('Исходное · SearXNG');
    await dialog.getByText('Отмена',{exact:true}).click();
  });
  expect(readFileSync(file,'utf8')).toBe(config);
});

test('English web preferences show the built-in default and fit a phone',async({page},info)=>{
  await withLocalModel(page,info,()=>{throw Error('unexpected model call')},async()=>{
    await page.evaluate(()=>localStorage.setItem('zero.appearance.v1',JSON.stringify({language:'en'})));
    await page.reload();
    await page.getByRole('button',{name:'Settings',exact:true}).click();
    const dialog=page.getByRole('dialog',{name:'Settings',exact:true});
    await page.setViewportSize({width:360,height:720});
    await dialog.locator('summary').filter({hasText:/^Web$/}).click();
    const provider=dialog.getByLabel('Search',{exact:true});
    await expect(provider.locator('option')).toHaveText(['Original · Built-in','Built-in','DuckDuckGo','Off']);
    await expect(dialog.getByLabel('Respect robots.txt').locator('option')).toHaveText(['Original · Yes','Yes','No']);
    await expect(dialog.getByLabel('Firecrawl fallback')).toBeVisible();
    await expect(dialog).not.toContainText('SearXNG');
    await expect.poll(()=>dialog.evaluate(el=>el.scrollWidth-el.clientWidth)).toBe(0);
    await provider.selectOption('off');
    await expect(dialog.getByLabel('Firecrawl fallback')).toBeHidden();
    // The local model fixture exits the UI through its Russian composer.
    await page.evaluate(()=>localStorage.setItem('zero.appearance.v1',JSON.stringify({language:'ru'})));
    await page.reload();
  },{trusted:null});
});
