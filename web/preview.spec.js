import {test,expect} from '@playwright/test';
import {withLocalModel} from './test-model.js';
import {writeFileSync} from 'node:fs';
import {resolve} from 'node:path';

test('local Markdown diagrams stay in the file and project HTML and SVG have isolated previews',async({page},info)=>{
  const outbound=[],errors=[];
  let requests=0;
  page.on('pageerror',e=>errors.push(String(e)));
  await page.route('https://**',route=>{outbound.push(route.request().url());return route.abort()});
  await withLocalModel(page,info,(_,response)=>{requests++;response.writeHead(500).end()},async({cwd})=>{
    const body='<h1 onclick="top.injected=1">Отчёт</h1><p>Проверено</p><script>top.injected=1</script>'+
      '<img src="https://example.invalid/x"><style>@import "https://example.invalid/a";</style>'+
      '<iframe src="https://example.invalid/b"></iframe><form></form>'+
      '<meta http-equiv="refresh" content="0;url=https://example.invalid/">';
    writeFileSync(resolve(cwd,'page.html'),'<!doctype html><html><body>'+body+'</body></html>');
    writeFileSync(resolve(cwd,'figure.svg'),'<svg viewBox="0 0 200 100" xmlns="http://www.w3.org/2000/svg"><text x="5" y="25">Схема</text><image href="https://example.invalid/c"/></svg>');
    writeFileSync(resolve(cwd,'diagram.md'),'~~~mermaid\ngraph TD\nA[Открыть] --> B[Проверить]\n~~~');
    const dialog=page.getByRole('dialog',{name:'Проект',exact:true});
    const row=name=>dialog.locator('.fx-list').getByRole('button',{name,exact:true});
    const feed=await page.locator('.feed').innerText();
    await page.keyboard.press('Control+Shift+F');
    await row('diagram.md').click();
    await dialog.getByRole('button',{name:'Просмотр диаграммы'}).click();
    const modal=page.getByRole('dialog',{name:'Просмотр результата'});
    await expect(modal.frameLocator('iframe').locator('svg text')).toHaveText(['Открыть','Проверить'],{timeout:3000});
    await expect(modal.getByLabel('Версия')).toBeHidden();
    await page.keyboard.press('Escape');
    await expect(modal).toHaveCount(0);
    await expect(dialog.locator('.md')).toBeVisible();
    await page.keyboard.press('Escape');
    for(const width of [1220,390]){
      await page.setViewportSize({width,height:820});
      await row('page.html').click();
      const frame=dialog.frameLocator('iframe');
      await expect(frame.locator('h1')).toHaveText('Отчёт');
      await expect(dialog.locator('iframe')).toHaveAttribute('sandbox','');
      await expect(frame.locator('form,script,iframe,img,style,[onclick]')).toHaveCount(0);
      await expect(dialog).toContainText('Скрипты');
      await dialog.getByRole('button',{name:'Исходник',exact:true}).click();
      await expect(dialog.locator('pre')).toContainText('<script>');
      await expect(dialog.locator('iframe')).toHaveCount(0);
      await dialog.getByRole('button',{name:'Просмотр',exact:true}).click();
      await expect(frame.locator('p')).toHaveText('Проверено');
      await page.screenshot({path:info.outputPath('html-'+width+'.png')});
      await page.keyboard.press('Escape');
      await row('figure.svg').click();
      await expect(frame.locator('svg text')).toHaveText('Схема');
      await expect(frame.locator('svg image')).toHaveCount(0);
      await page.keyboard.press('Escape');
    }
    await page.keyboard.press('Escape');
    await expect(dialog).toHaveCount(0);
    expect(await page.locator('.feed').innerText()).toBe(feed);
    expect(requests).toBe(0);
    expect(outbound).toEqual([]);
    expect(errors).toEqual([]);
  });
});

test('one finished HTML document opens inline and exports an isolated snapshot',async({page},info)=>{
  const outbound=[],errors=[];
  page.on('pageerror',e=>errors.push(String(e)));
  await page.route('https://**',route=>{outbound.push(route.request().url());return route.abort()});
  const html='<html><body><h1>Проверка 5162</h1><p>Порядок</p><script>window.injected=1</script>'+
    '<img src="https://example.invalid/x"><iframe src="https://example.invalid/a"></iframe>'+
    '<div style="background:url(https://example.invalid/bg)" onclick="top.injected=1">тест</div></body></html>';
  let resume;
  await withLocalModel(page,info,(_,response)=>{
    response.writeHead(200,{'Content-Type':'text/event-stream'});
    const send=(content,finish_reason=null)=>response.write('data: '+JSON.stringify(
      {model:'fixture',choices:[{index:0,delta:{role:'assistant',content},finish_reason}]})+'\n\n');
    send('~~~html\n'+html+'\n');
    resume=()=>{send('~~~','stop');response.end('data: [DONE]\n\n')};
  },async({ready})=>{
    const draft=page.getByLabel('Задача',{exact:true});
    await draft.fill('Составь страницу');
    await draft.press('Enter');
    const result=page.locator('article.delta .md').last();
    const frame=result.locator('iframe');
    await expect(result.locator('pre')).toContainText('5162');
    await expect(frame).toHaveCount(0);
    resume();
    await ready();
    await expect(frame).toHaveAttribute('sandbox','');
    await expect(frame.contentFrame().locator('h1')).toHaveText('Проверка 5162');
    await expect(frame.contentFrame().locator('script,img,iframe,[style],[onclick]')).toHaveCount(0);
    await expect(result.locator('pre')).toBeHidden();
    await expect(page.getByRole('dialog')).toHaveCount(0);
    await draft.fill('Новый черновик');
    for(const width of [1240,390]){
      await page.setViewportSize({width,height:820});
      await expect(frame).toBeVisible();
      expect(await result.evaluate(d=>d.scrollWidth<=d.clientWidth+1)).toBe(true);
      await frame.screenshot({path:info.outputPath('result-'+width+'.png')});
    }
    const downloading=page.waitForEvent('download');
    await result.getByText('Сохранить вид SVG').click();
    const download=await downloading;
    expect(download.suggestedFilename()).toMatch(/\.svg$/);
    const saved=await (await import('node:fs/promises')).readFile(await download.path(),'utf8');
    expect(saved).toContain('Проверка 5162');
    expect(saved).not.toMatch(/example\.invalid|onclick|<script|<iframe|<img|<style/);
    await result.getByRole('button',{name:'Исходник'}).click();
    await expect(result.locator('pre')).toBeVisible();
    await expect(frame).toBeHidden();
    await result.getByRole('button',{name:'Просмотр',exact:true}).click();
    await expect(frame).toBeVisible();
    await result.getByRole('button',{name:'Просмотр HTML'}).click();
    await expect(page.getByRole('dialog')).toBeVisible();
    await page.keyboard.press('Escape');
    await expect(draft).toHaveValue('Новый черновик');
    expect(outbound).toEqual([]);
    expect(errors).toEqual([]);
  });
});

test('safe HTML, SVG and flowchart previews, switching versions and local export',async({page},info)=>{
  const outbound=[],errors=[];
  page.on('pageerror',e=>errors.push(String(e)));
  await page.route('https://**',route=>{outbound.push(route.request().url());return route.abort()});
  const fence=(type,s)=>['~~~'+type,s,'~~~'].join('\n');
  const content=[
    fence('html','<!doctype html><html><body><h1>Первая</h1></body></html>'),
    fence('html','<html><body><h1 onclick="top.injected=1">Вторая</h1><details><summary>Сводка</summary><p>Проверено</p></details>'+
      '<script>top.injected=1</script><img src="https://example.invalid/a"><style>@import "https://example.invalid/b";</style>'+
      '<a href="https://example.invalid/c">ссылка</a><meta http-equiv="refresh" content="0;url=https://example.invalid/d">'+
      '<form><input name="outerHTML"></form><iframe src="https://example.invalid/e"></iframe></body></html>'),
    fence('svg','<svg viewBox="0 0 280 90"><rect x="10" y="10" width="260" height="70" rx="8" fill="#cfeae2"/>'+
      '<text x="50" y="51">Задача</text><image href="https://example.invalid/f"/><foreignObject><p>Чужой</p></foreignObject></svg>'),
    fence('mermaid','flowchart LR\nA[Чтение] --> B[Проверка] --> C[Отчёт]'),
    fence('mermaid','sequenceDiagram\nAlice->>Bob: Hello'),
    fence('mermaid','graph TD\nA --> B --> A'),
    fence('text','только текст'),
  ].join('\n\n');
  await withLocalModel(page,info,(_,response)=>{
    response.writeHead(200,{'Content-Type':'text/event-stream'});
    response.end('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta:{role:'assistant',content},finish_reason:'stop'}]})+'\n\ndata: [DONE]\n\n');
  },async({ready})=>{
    const task=page.getByLabel('Задача',{exact:true});
    await task.fill('Примеры');
    await task.press('Enter');
    const open=kind=>page.getByRole('button',{name:'Просмотр '+kind,exact:true});
    await expect(open('HTML')).toHaveCount(2);
    await ready();
    await expect(page.locator('.md pre')).toHaveCount(7);
    await expect(page.locator('iframe')).toHaveCount(0);
    await open('HTML').last().click();
    const modal=page.getByRole('dialog',{name:'Просмотр результата'});
    const frame=modal.frameLocator('iframe');
    const close=()=>modal.getByRole('button',{name:'Закрыть',exact:true}).click();
    await expect(modal.locator('iframe')).toHaveAttribute('sandbox','');
    await expect(frame.locator('h1')).toHaveText('Вторая');
    await frame.locator('summary').click();
    await expect(frame.locator('details p')).toBeVisible();
    await expect(frame.locator('script,img,a,iframe,form,input,link,meta[http-equiv="refresh"],[onclick]')).toHaveCount(0);
    const download=page.waitForEvent('download');
    await modal.getByText('Сохранить HTML').click();
    const file=await download;
    const saved=await (await import('node:fs/promises')).readFile(await file.path(),'utf8');
    expect(saved).toContain('Вторая');
    expect(saved).not.toMatch(/example\.invalid|onclick|<script|<iframe|<form/);
    await modal.getByLabel('Версия').selectOption({index:0});
    await expect(frame.locator('h1')).toHaveText('Первая');
    await page.keyboard.press('Escape');
    await expect(modal).toHaveCount(0);
    await open('SVG').click();
    await expect(frame.locator('svg text')).toHaveText('Задача');
    await expect(frame.locator('image,foreignObject')).toHaveCount(0);
    await close();
    await page.setViewportSize({width:390,height:844});
    await page.reload();await ready();
    await expect(open('диаграммы')).toHaveCount(1);
    await open('диаграммы').click();
    await expect(frame.locator('svg text')).toHaveText(['Чтение','Проверка','Отчёт']);
    expect(await modal.evaluate(d=>d.scrollWidth<=d.clientWidth+1)).toBe(true);
    await modal.screenshot({path:info.outputPath('diagram.png')});
    await close();
    expect(outbound).toEqual([]);
    expect(errors).toEqual([]);
  });
});
