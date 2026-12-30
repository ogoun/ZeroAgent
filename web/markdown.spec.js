import {test,expect} from '@playwright/test';
import {withLocalModel} from './test-model.js';

test('reply icon copies only the selected source Markdown, including in general chat',async({page},info)=>{
  const replies=['**Итог**\n\n```js\nconst n=1;\n```','[Ссылка](https://example.org/doc)'];
  let index=0;
  await page.addInitScript(()=>{
    // Keep the host clipboard untouched.
    Object.defineProperty(navigator,'clipboard',{value:{writeText:async text=>{
      if(window.refuse)throw Error('denied');
      window.copied=text;
    }}});
  });
  await withLocalModel(page,info,(_,response)=>{
    response.writeHead(200,{'Content-Type':'text/event-stream'});
    for(const [delta,finish_reason] of [[{role:'assistant',content:replies[index++]},null],[{},'stop']])
      response.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
    response.end('data: [DONE]\n\n');
  },async({ready})=>{
    const send=async text=>{
      await page.getByLabel('Задача',{exact:true}).fill(text);
      await page.getByLabel('Отправить',{exact:true}).click();
      await ready();
    };
    const card=page.locator('.feed .delta');
    const copy=card.getByRole('button',{name:'Копировать ответ'});
    await send('Результат');
    await expect(card.locator('pre')).toBeVisible();
    await copy.focus();
    await copy.press('Space');
    await expect(card.getByRole('status')).toHaveText('Скопировано');
    expect(await page.evaluate(()=>window.copied)).toBe(replies[0]);
    await send('/chat');
    await expect(page.locator('.path strong')).toHaveText('Общий разговор');
    await page.setViewportSize({width:360,height:720});
    await send('Ссылка');
    await expect(card.getByRole('link')).toBeVisible();
    await page.evaluate(()=>window.refuse=true);
    await copy.click();
    await expect(card.getByRole('status')).toContainText('Не удалось скопировать');
    expect(await page.evaluate(()=>window.copied)).toBe(replies[0]);
    await page.evaluate(()=>window.refuse=false);
    await copy.click();
    await expect(card.getByRole('status')).toHaveText('Скопировано');
    expect(await page.evaluate(()=>window.copied)).toBe(replies[1]);
    await send('/back');
    await expect(card.locator('pre')).toBeVisible();
    await copy.click();
    await expect.poll(()=>page.evaluate(()=>window.copied)).toBe(replies[0]);
  },{trusted:null});
});

for(const phone of [false,true])test.describe(phone?'phone':'desktop',()=>{
if(phone)test.use({viewport:{width:360,height:740},hasTouch:true,isMobile:true});
test('streaming keeps earlier lines, selection, code scroll and the reading position',async({page},info)=>{
  let stream;
  const send=(content,finish_reason=null)=>stream.write('data: '+JSON.stringify({
    model:'fixture',choices:[{index:0,delta:{content},finish_reason}]})+'\n\n');
  await withLocalModel(page,info,(_,response)=>{
    stream=response;
    stream.writeHead(200,{'Content-Type':'text/event-stream'});
    send('Начало ответа\n\n~~~txt\n'+Array.from({length:90},(_,i)=>'word'+i).join(' ')+'\n~~~\n\n'+
      Array.from({length:38},(_,i)=>'Строка '+i+' для проверки.\n\n').join('')+'Последняя\n\n---\n\n');
  },async({ready})=>{
    const task=page.getByLabel('Задача',{exact:true});
    // A scroll queued for the previous height can arrive between painting
    // the first long answer and ResizeObserver seeing its new height.
    if(!phone)await page.locator('.stream').evaluate(el=>{
      const observer=new MutationObserver(()=>{
        if(!el.querySelector('article.delta .md'))return;
        observer.disconnect();
        el.dispatchEvent(new Event('scroll'));
        window.replayedScroll=true;
      });
      observer.observe(el,{childList:true,subtree:true});
    });
    await task.fill('Проверка прокрутки');
    await task.press('Control+Enter');
    const card=page.locator('article.delta .md').last();
    const last=card.locator('p').last();
    await expect(last).toHaveText('Последняя');
    if(!phone)expect(await page.evaluate(()=>window.replayedScroll)).toBe(true);
    const gap=()=>page.locator('.stream').evaluate(el=>el.scrollHeight-el.scrollTop-el.clientHeight);
    await expect.poll(gap).toBeLessThan(3);
    const top=await card.evaluate(node=>{
      const el=node.closest('.stream');
      el.scrollTop-=54;
      const code=node.querySelector('pre');
      code.scrollLeft=80;
      const p=node.querySelector('p:last-of-type').previousElementSibling;
      const range=document.createRange();
      range.selectNodeContents(p);
      const selection=getSelection();
      selection.removeAllRanges();
      selection.addRange(range);
      window.prefix=[node.firstChild,code,p];
      return [el.scrollTop,p.getBoundingClientRect().top];
    });
    await expect.poll(gap).toBeGreaterThan(50);
    for(let i=1;i<=4;i++){
      send('**Шаг '+i+'**\n\n---\n\n');
      await expect(card.locator('p strong').last()).toHaveText('Шаг '+i);
      expect(await card.evaluate(node=>{
        const [first,code,p]=window.prefix;
        return [node.firstChild===first,code.scrollLeft,p.isConnected,getSelection().toString(),
          [node.closest('.stream').scrollTop,p.getBoundingClientRect().top]];
      })).toEqual([true,80,true,'Строка 37 для проверки.',top]);
    }
    await card.evaluate(node=>{
      getSelection().removeAllRanges();
      const el=node.closest('.stream');
      el.scrollTop=el.scrollHeight;
    });
    await expect.poll(gap).toBeLessThan(3);
    send('## Конец\n\nТекст в конце\n\n---\n\n');
    await expect(last).toHaveText('Текст в конце');
    await expect.poll(gap).toBeLessThan(3);
    send('','stop');
    stream.end('data: [DONE]\n\n');
    await ready();
  });
});
});

test('a stream in code never paints tokens below the block or rebuilds earlier text',async({page},info)=>{
  await withLocalModel(page,info,()=>{throw Error('unexpected inference')},async()=>{
    const result=await page.evaluate(async()=>{
      await import('/markdown.js');
      const box=document.querySelector('.stream');
      const node=document.createElement('div');
      box.append(node);
      let end,started,release;
      const pending=new Promise(resolve=>started=resolve);
      const rendered=new Promise(resolve=>end=resolve);
      const paragraph='<p>Строка перед кодом</p>\n';
      window.markdown(node,async text=>{
        if(text==='A')return {html:paragraph+'<pre>A</pre>'};
        if(text==='AB')await new Promise(resolve=>{release=resolve;started()});
        if(text.length===102)end();
        return {html:paragraph+'<pre>'+text+'</pre>'};
      },'A',async()=>()=>{});
      const frame=()=>new Promise(resolve=>requestAnimationFrame(resolve));
      while(!node.querySelector('pre'))await frame();
      const label=node.firstChild, pre=node.querySelector('pre');
      const y=label.getBoundingClientRect().top;
      node.updateAnswer('AB');
      await pending;
      const leaks=[];
      const check=()=>{
        for(const n of node.childNodes)if(n.nodeType===3 && n.data.trim())leaks.push(n.data);
      };
      for(let i=1;i<=100;i++)node.updateAnswer('AB'+'c'.repeat(i));
      await frame();
      check();
      release();
      await frame();
      check();
      await rendered;
      await frame();
      const stable=node.firstChild===label && pre.isConnected && label.getBoundingClientRect().top===y;
      node.remove();
      return {stable,leaks,length:pre.textContent.length};
    });
    expect(result).toEqual({stable:true,leaks:[],length:102});
  });
});

test('a late Markdown paragraph preserves the space before the next token',async({page},info)=>{
  await withLocalModel(page,info,()=>{throw Error('unexpected inference')},async()=>{
    const text=await page.evaluate(async()=>{
      await import('/markdown.js');
      const node=document.createElement('div');
      document.body.append(node);
      let release,got;
      const started=new Promise(resolve=>got=resolve);
      window.markdown(node,()=>new Promise(resolve=>{release=resolve;got()}),'Текст ');
      await started;
      node.updateAnswer('Текст продолжается');
      release({html:'<p>Текст</p>\n'});
      await new Promise(resolve=>setTimeout(resolve,0));
      const value=[node.textContent,node.querySelector('p')?.textContent];
      node.remove();
      return value;
    });
    expect(text).toEqual(['Текст продолжается','Текст продолжается']);
    const partial=await page.evaluate(async()=>{
      const el=document.body.appendChild(document.createElement('div'));
      window.markdown(el,async()=>({html:'<p>Строка</p>\n'}),'Строка ');
      while(!el.querySelector('p'))await new Promise(resolve=>requestAnimationFrame(resolve));
      const result=el.textContent;
      el.remove();
      return result;
    });
    expect(partial).toBe('Строка ');
  });
});

test('Markdown in a streamed answer, reload and mobile layout with no tracking requests',async({page},info)=>{
  test.setTimeout(50000);
  let stream;
  const external=[],errors=[];
  page.on('pageerror',e=>errors.push(String(e)));
  await page.route('https://**',route=>{external.push(route.request().url());return route.abort()});
  const send=(delta,finish_reason=null)=>stream.write('data: '+JSON.stringify({
    model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
  await withLocalModel(page,info,(_,response)=>{
    stream=response;
    stream.writeHead(200,{'Content-Type':'text/event-stream'});
    send({role:'assistant',content:'## Итог проверки\n\n**Готово** и `bfg`.\n\n- первый\n- вто'});
  },async({ready})=>{
    const post=(auth,body)=>page.evaluate(async({auth,body})=>(await fetch('/api/markdown',{
      method:'POST',headers:auth?{'X-ZeroAgent':sessionStorage.getItem('zeroagent')}:{},body
    })).status,{auth,body});
    expect(await post(false,'"hello"')).toBe(401);
    expect(await post(true,'{}')).toBe(400);
    expect(await post(true,JSON.stringify('x'.repeat(262145)))).toBe(413);
    const task=page.getByLabel('Задача',{exact:true});
    await task.fill('Покажи **итог**');
    await task.press('Enter');
    const card=page.locator('article.delta .md');
    await expect(card.getByRole('heading',{name:'Итог проверки'})).toBeVisible();
    await expect(card.locator('li')).toHaveCount(2);
    await expect(card.locator('strong')).toHaveText('Готово');
    await expect(page.locator('.accepted').last()).toContainText('**итог**');
    send({content:'рой\n\n| Проект | Готовность |\n|---|---|\n| Библиотека | 100% |\n\n```rust\nlet a = 1 < 2;\n// продолжение кода\n'});
    await expect(card.locator('tbody td').last()).toHaveText('100%');
    await expect(card.locator('pre code')).toContainText('1 < 2');
    send({content:'// '+ 'длинная_строка_'.repeat(9)+'\n```\n\n[Описание](https://example.org/doc) [файл](file:///a) [внутри](/api/tree)\n\n'});
    send({content:'![описание](https://example.org/pixel) <script>window.injected=true</script>\n\n> Подробности ниже.'});
    send({},'stop');
    stream.end('data: [DONE]\n\n');
    await ready();
    const check=async()=>{
      await expect(card.locator('blockquote')).toHaveText('Подробности ниже.');
      await expect(card.locator('li').last()).toHaveText('второй');
      await expect(card.locator('pre span').first()).toBeVisible();
      await expect.poll(()=>page.evaluate(()=>Array.from(document.styleSheets).some(s=>s.href?.endsWith('/highlight.css')))).toBe(true);
      await expect(card.locator('a[href]')).toHaveCount(1);
      await expect(card.locator('a[href]')).toHaveAttribute('rel','noopener noreferrer');
      await expect(card.locator('a[href]')).toHaveAttribute('target','_blank');
      await expect(card.locator('img,script,iframe,style')).toHaveCount(0);
      expect(await page.evaluate(()=>!!window.injected)).toBe(false);
      expect(external).toEqual([]);
      expect(errors).toEqual([]);
    };
    await check();
    await card.screenshot({path:info.outputPath('desktop.png')});
    await page.setViewportSize({width:390,height:844});
    await page.reload();
    await ready();
    await check();
    expect(await card.evaluate(node=>node.scrollWidth<=node.clientWidth+1)).toBe(true);
    expect(await card.locator('pre').evaluate(node=>node.scrollWidth>node.clientWidth)).toBe(true);
    await card.screenshot({path:info.outputPath('mobile.png')});
  });
});

test('ordered steps resume at 5 and 11 after bold captions in a streaming answer',async({page},info)=>{
  await page.setViewportSize({width:1280,height:1200});
  const steps=['Загрузка','Ввод','Resume','Пресет','Глоссарий главы','Черновик','Редактура','Постобработка','Ревьюер','Журналирование','Выход'];
  const line=i=>i+'. **'+steps[i-1]+'** — описание шага с `code`.';
  let stream;
  const push=(content,finish_reason=null)=>stream.write('data: '+JSON.stringify({
    model:'fixture',choices:[{index:0,delta:{content},finish_reason}]})+'\n\n');
  await withLocalModel(page,info,(_,response)=>{
    stream=response;
    stream.writeHead(200,{'Content-Type':'text/event-stream'});
    push(['**Подготовка**',...[1,2,3,4].map(line),'','**На каждую главу**','5. **Глос'].join('\n'));
  },async({ready})=>{
    await page.getByLabel('Задача',{exact:true}).fill('Покажи этапы перевода');
    await page.getByLabel('Отправить',{exact:true}).click();
    const md=page.locator('article.delta .md');
    await expect(md.locator('ol').first().locator('li')).toHaveCount(4);
    push(line(5).slice('5. **Глос'.length)+'\n'+[6,7,8,9,10].map(line).join('\n')+'\n\n**Сборка**\n1');
    await expect(md.locator('ol[start="5"] li')).toHaveCount(6);
    push(line(11).slice(1)+'\n\nОтдельно есть контроль полноты.');
    push('','stop');
    stream.end('data: [DONE]\n\n');
    await ready();
    const check=async()=>{
      await expect(md.locator('ol')).toHaveCount(3);
      await expect(md.locator('ol[start="11"] li')).toHaveCount(1);
      await expect(md.locator('li strong')).toHaveText(steps);
      await expect(md.locator('li code')).toHaveCount(11);
      await expect(md.locator('p')).toHaveText(['Подготовка','На каждую главу','Сборка','Отдельно есть контроль полноты.']);
    };
    await check();
    await page.locator('article.delta').screenshot({path:info.outputPath('steps.png')});
    await page.setViewportSize({width:390,height:844});
    await page.reload();await ready();await check();
  });
});

test('Markdown sample follows the OS theme and preserves raw text if rendering is unavailable',async({page},info)=>{
  const source=[
    '## Как запустить агента','',
    'Откройте **папку проекта** в терминале и выберите интерфейс.','',
    '| Команда | Где работать |','|---|---|','| `bfg` | В терминале |','| `bfg ui` | В браузере |','',
    '### Запуск в PowerShell','','```powershell','Set-Location "C:\\Projects\\Example"','bfg ui','```','',
    '1. Откройте ссылку из терминала.','2. Введите одноразовый код.','3. Опишите задачу.','',
    '> В настройках можно выбрать режим работы и подключить память.'
  ].join('\n');
  await withLocalModel(page,info,(_,response)=>{
    response.writeHead(200,{'Content-Type':'text/event-stream'});
    for(const [delta,finish_reason] of [[{role:'assistant',content:source},null],[{},'stop']]){
      response.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
    }
    response.end('data: [DONE]\n\n');
  },async({ready})=>{
    await page.setViewportSize({width:1280,height:1010});
    await page.getByLabel('Задача',{exact:true}).fill('Как начать работу с ZeroAgent в Windows?');
    await page.getByLabel('Отправить',{exact:true}).click();
    const card=page.locator('article.delta');
    await expect(card.locator('h2')).toHaveText('Как запустить агента');
    await ready();
    await expect(card.locator('ol li')).toHaveCount(3);
    const colors=new Set();
    for(const colorScheme of ['light','dark']){
      await page.emulateMedia({colorScheme});
      // The OS preference reaches the theme selector via an asynchronous change event.
      await expect(page.locator('html')).toHaveAttribute('data-theme',colorScheme);
      await expect(card.locator('table')).toHaveCSS('display','block');
      await expect(card.locator('pre code')).toContainText('Set-Location');
      colors.add(await card.evaluate(node=>getComputedStyle(node).color));
      await card.screenshot({path:info.outputPath(colorScheme+'.png')});
    }
    expect(colors.size).toBe(2);
    await page.route('**/api/markdown',route=>route.fulfill({status:503,body:''}));
    await page.reload();
    await ready();
    await expect(card.locator('div')).toHaveText(source);
    await expect(card.locator('table,h2')).toHaveCount(0);
  });
});
