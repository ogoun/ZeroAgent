import {test, expect} from '@playwright/test';
import {media} from './test-media.js';
import {writeFileSync,mkdirSync,linkSync,symlinkSync,unlinkSync,existsSync,readFileSync} from 'node:fs';
import {execFileSync} from 'node:child_process';
import {resolve} from 'node:path';
import {withLocalModel} from './test-model.js';

const panel=page=>page.getByRole('dialog',{name:'Проект',exact:true});
const row=(dialog,name)=>dialog.locator('.fx-list').getByRole('button',{name,exact:true});
const offline=(_,res)=>res.writeHead(500).end();

test('manual edit preserves BOM and CRLF, draft and checkpoint on desktop and phone',async({page},info)=>{
  let calls=0;
  await withLocalModel(page,info,(...args)=>{calls++;return offline(...args)},async({cwd})=>{
    const file=resolve(cwd,'chapter.txt'), original='\uFEFFНачало\r\nПервая строка\r\n';
    const input=page.getByLabel('Задача',{exact:true}), dialog=panel(page);
    const editor=page.getByRole('dialog',{name:'Редактор файла'});
    const area=editor.getByRole('textbox');
    await input.fill('Не потерять черновик');
    const before=await page.locator('.feed').innerText();
    for(const width of [1220,390]){
      await page.setViewportSize({width,height:820});
      writeFileSync(file,original);
      await page.keyboard.press('Control+Shift+F');
      await row(dialog,'chapter.txt').click();
      await dialog.getByRole('button',{name:'Править',exact:true}).click();
      await expect(area).toHaveValue('Начало\nПервая строка\n');
      await area.fill('Правка\nВторая строка '+width);
      await page.keyboard.press('Control+s');
      await expect(editor).toContainText('[y/N]');
      await page.keyboard.press('Enter');
      await expect(area).toBeFocused();
      expect(readFileSync(file,'utf8')).toBe(original);
      await page.keyboard.press('Escape');
      await expect(editor).toContainText('Отменить правки');
      await page.keyboard.press('Escape');
      await expect(area).toHaveValue('Правка\nВторая строка '+width);
      await editor.getByRole('button',{name:'Сохранить',exact:true}).click();
      await expect(editor).toContainText('[y/N]');
      const buttons=await editor.locator('button:visible').evaluateAll(nodes=>nodes.map(n=>n.offsetTop));
      expect(buttons).toHaveLength(2);
      expect(buttons[0]).toBe(buttons[1]);
      expect(await editor.evaluate(el=>el.scrollWidth<=el.clientWidth)).toBe(true);
      await page.screenshot({path:info.outputPath('editor-'+width+'.png')});
      await editor.getByRole('button',{name:'Да (y)'}).click();
      await expect(editor).toHaveCount(0);
      await expect(dialog.locator('.fx-stage')).toContainText('Вторая строка '+width);
      expect(readFileSync(file,'utf8')).toBe('\uFEFFПравка\r\nВторая строка '+width);
      await dialog.getByText('История изменений').click();
      await expect(dialog.locator('.fx-history code').first()).toHaveText('Снимок перед ручной правкой');
      await dialog.getByRole('button',{name:'Найти снимок'}).first().click();
      await expect(dialog).toContainText('Копия перед сохранением в редакторе.');
      await expect(dialog.locator('.fx-point')).toHaveCount(1);
      await expect(dialog.locator('.fx-point').first()).toContainText('chapter.txt');
      await page.keyboard.press('Escape');
      await expect(dialog.locator('.fx-stage')).toContainText('Вторая строка '+width);
      await page.keyboard.press('Escape');
      await page.keyboard.press('Escape');
      await expect(input).toHaveValue('Не потерять черновик');
    }
    expect(await page.locator('.feed').innerText()).toBe(before);
    expect(calls).toBe(0);
  });
});

test('compare checkpoint, take one section and guard against drift and path substitution',async({page},info)=>{
  test.setTimeout(50000);
  let calls=0,comparison;
  page.on('request',req=>{
    if(req.url().endsWith('/api/workspace') && req.postDataJSON().action==='compare')comparison=req.postDataJSON();
  });
  await withLocalModel(page,info,(...args)=>{calls++;return offline(...args)},async({cwd})=>{
    const file=resolve(cwd,'chapter.txt'), other=resolve(cwd,'another.txt');
    const prefix='\uFEFF', old=prefix+'вчера\r\nсередина\r\nтри\r\n', now=prefix+'сегодня\r\nсередина\r\nконец';
    writeFileSync(file,old);
    writeFileSync(other,'never disclose');
    const dialog=panel(page),editor=page.getByRole('dialog',{name:'Редактор файла'});
    const review=page.getByRole('dialog',{name:'Сравнение со снимком'});
    const input=page.getByLabel('Задача',{exact:true});
    await input.fill('Сохранить черновик');
    const before=await page.locator('.feed').innerText();
    await page.keyboard.press('Control+Shift+F');
    await row(dialog,'chapter.txt').click();
    await dialog.getByRole('button',{name:'Править',exact:true}).click();
    await editor.getByRole('textbox').fill('сегодня\nсередина\nконец');
    await page.keyboard.press('Control+s');
    await page.keyboard.press('y');
    await expect(editor).toHaveCount(0);
    expect(readFileSync(file,'utf8')).toBe(now);
    await dialog.getByRole('button',{name:'Контрольные точки'}).click();
    const compare=dialog.getByRole('button',{name:'Сравнить chapter.txt'}).first();
    await expect(compare).toBeVisible();
    expect(comparison).toBeUndefined();
    const propose=review.getByRole('button',{name:'В редактор'});
    const refuse=async patch=>{
      const body=await page.evaluate(async data=>{
        const resp=await fetch('/api/workspace',{method:'POST',headers:{'X-ZeroAgent':sessionStorage.getItem('zeroagent')},body:JSON.stringify(data)});
        return resp.ok?resp.json():null;
      },{...comparison,...patch});
      expect(!body || body.unavailable || body.untrusted).toBeTruthy();
      expect(body?.text).toBeUndefined();
    };
    for(const width of [1220,390]){
      await page.setViewportSize({width,height:840});
      await compare.click();
      await expect(review).toContainText('Выбрано 0 из 2');
      await expect(propose).toBeDisabled();
      await expect(review.locator('.fx-plus').first()).toContainText('вчера');
      await expect(review.locator('.fx-minus').first()).toContainText('сегодня');
      await review.getByRole('button',{name:'Выбрать всё'}).click();
      await expect(review).toContainText('Выбрано 2 из 2');
      await review.getByRole('checkbox').last().uncheck();
      await expect(review).toContainText('Выбрано 1 из 2');
      expect(await review.evaluate(el=>el.scrollWidth<=el.clientWidth)).toBe(true);
      await page.screenshot({path:info.outputPath('compare-'+width+'.png')});
      if(width===1220){
        await refuse({path:'another.txt'});
        await refuse({path:'../chapter.txt'});
        await refuse({reference:'../x'});
        linkSync(file,resolve(cwd,'hard.txt'));
        await refuse({});
        unlinkSync(resolve(cwd,'hard.txt'));
      }
      await propose.click();
      await expect(editor.getByRole('textbox')).toHaveValue('вчера\nсередина\nконец');
      expect(readFileSync(file,'utf8')).toBe(now);
      await page.keyboard.press('Control+s');
      await expect(editor).toContainText('[y/N]');
      if(width===1220){
        writeFileSync(file,'outside');
        await page.keyboard.press('y');
        await expect(editor).toContainText('изменился');
        expect(readFileSync(file,'utf8')).toBe('outside');
        await page.keyboard.press('Escape');
        await page.keyboard.press('y');
        await expect(editor).toHaveCount(0);
        await expect(review).toContainText('Выбрано 1 из 2');
        await page.keyboard.press('Escape');
        await expect(compare).toBeFocused();
        writeFileSync(file,now);
      }else{
        await page.keyboard.press('y');
        await expect(editor).toHaveCount(0);
        await expect(review).toHaveCount(0);
        await expect(dialog.locator('.fx-point')).toHaveCount(2);
        await expect(dialog).toContainText('Создана новая контрольная точка');
        expect(readFileSync(file,'utf8')).toBe(prefix+'вчера\r\nсередина\r\nконец');
      }
    }
    expect(readFileSync(other,'utf8')).toBe('never disclose');
    writeFileSync(resolve(cwd,'AGENTS.md'),'changed');
    await refuse({});
    await page.keyboard.press('Escape');
    await expect(input).toHaveValue('Сохранить черновик');
    expect(await page.locator('.feed').innerText()).toBe(before);
    expect(calls).toBe(0);
  });
});

test('manual editor keeps the draft after an external edit and rejects stale or unsafe requests',async({page},info)=>{
  let save;
  page.on('request',req=>{if(req.url().endsWith('/api/file-edit'))save=req.postDataJSON()});
  await withLocalModel(page,info,offline,async({cwd})=>{
    const file=resolve(cwd,'doc.txt');
    writeFileSync(file,'original');
    await page.keyboard.press('Control+Shift+F');
    const dialog=panel(page), editor=page.getByRole('dialog',{name:'Редактор файла'});
    await row(dialog,'doc.txt').click();
    await dialog.getByRole('button',{name:'Править',exact:true}).click();
    await editor.getByRole('textbox').fill('mine');
    writeFileSync(file,'changed elsewhere');
    await page.keyboard.press('Control+s');
    await page.keyboard.press('y');
    await expect(editor).toContainText('изменился');
    expect(readFileSync(file,'utf8')).toBe('changed elsewhere');
    await expect(editor.getByRole('textbox')).toHaveValue('mine');
    await page.keyboard.press('Escape');
    await page.keyboard.press('y');
    await expect(editor).toHaveCount(0);
    const refused=async extra=>{
      const result=await page.evaluate(async body=>{
        const res=await fetch('/api/file-edit',{method:'POST',headers:{'X-ZeroAgent':sessionStorage.getItem('zeroagent')},body:JSON.stringify(body)});
        return res.ok && (await res.json()).saved;
      },{...save,...extra});
      expect(result).toBeFalsy();
    };
    writeFileSync(file,'original');
    writeFileSync(resolve(cwd,'other.txt'),'original');
    await refused({confirm:false});
    await refused({path:'other.txt'});
    await refused({path:'../doc.txt'});
    await refused({text:'\0'});
    await refused({text:'x'.repeat(65537)});
    expect(readFileSync(file,'utf8')).toBe('original');
    expect(readFileSync(resolve(cwd,'other.txt'),'utf8')).toBe('original');
    linkSync(file,resolve(cwd,'hard.txt'));
    await refused({});
    unlinkSync(resolve(cwd,'hard.txt'));
    writeFileSync(resolve(cwd,'AGENTS.md'),'changed');
    await refused({});
    expect(readFileSync(file,'utf8')).toBe('original');
    await page.keyboard.press('Escape');
    await page.keyboard.press('Escape');
  });
});

test('manual edit unavailable while planning or reading and for mixed endings',async({page},info)=>{
  await withLocalModel(page,info,offline,async({cwd,ready})=>{
    const file=resolve(cwd,'doc.txt'), dialog=panel(page);
    for(const mode of ['auto','plan','read-only']){
      writeFileSync(file,mode==='auto'?'abc\r\nsecond\n':'abc');
      if(mode!=='auto'){
        await page.getByLabel('Режим работы').selectOption(mode);
        await expect(page.getByLabel('Режим работы')).toHaveValue(mode);
        await ready();
      }
      await page.keyboard.press('Control+Shift+F');
      await row(dialog,'doc.txt').click();
      await expect(dialog.locator('.fx-stage')).toContainText('abc');
      await expect(dialog.getByRole('button',{name:'Править',exact:true})).toHaveCount(0);
      await page.keyboard.press('Escape');
      await page.keyboard.press('Escape');
    }
  });
});

test('outside node lists an approved read without exposing its directory or loading the file again',async({page},info)=>{
  const dir=info.outputPath('private-folder');
  mkdirSync(dir);
  const path=resolve(dir,'chapter.txt');
  writeFileSync(path,'only for the approved read');
  const requests=[];
  page.on('request',req=>{
    if(req.url().endsWith('/api/workspace'))requests.push(req.postDataJSON());
  });
  let calls=0;
  await withLocalModel(page,info,()=>{
    calls++;
    return {index:0,id:'external',type:'function',function:{name:'read',arguments:JSON.stringify({path})}};
  },async({ready})=>{
    const input=page.getByLabel('Задача',{exact:true});
    await input.fill('Прочитай внешний файл');
    await input.press('Enter');
    await page.getByRole('button',{name:'Да (y)',exact:true}).click();
    await expect(page.locator('.feed')).toContainText('Ответ принят');
    await ready();
    await input.fill('Сохранить черновик');
    await page.keyboard.press('Control+Shift+F');
    const dialog=panel(page);
    for(const width of [1220,390]){
      await page.setViewportSize({width,height:820});
      const report=page.waitForResponse(r=>r.url().endsWith('/api/workspace') && r.request().postDataJSON().action==='outside');
      await dialog.getByRole('button',{name:'Вне проекта',exact:true}).click();
      const response=await report;
      expect(response.status()).toBe(200);
      await expect(dialog.locator('.fx-point')).toContainText('chapter.txt');
      const rows=await response.json();
      expect(rows.rows).toHaveLength(1);
      expect(rows.rows[0]).toMatchObject({name:'chapter.txt',access:'read'});
      expect(JSON.stringify(rows)).not.toMatch(/private-folder|only for the approved read/);
      await expect(dialog.locator('.fx-point a,.fx-point button')).toHaveCount(0);
      await expect(dialog).toContainText('Чтение');
      await page.screenshot({path:info.outputPath('outside-'+width+'.png')});
      await page.keyboard.press('Escape');
      await expect(dialog.getByPlaceholder('Найти в папке')).toBeVisible();
    }
    await page.keyboard.press('Escape');
    await expect(input).toHaveValue('Сохранить черновик');
    expect(requests.some(r=>r.action==='preview'||r.path?.includes('chapter.txt'))).toBe(false);
    expect(calls).toBe(1);
  });
});

for(const end of ['question','answer','pause'])test('read while the agent works · '+end,async({page},info)=>{
  const requests=[],files=[],stops=[];
  let release,send;
  const gate=new Promise(resolve=>{release=resolve});
  page.on('request',req=>{
    if(req.url().endsWith('/api/workspace'))files.push(req.postDataJSON().id);
  });
  await page.route('**/api/act',async route=>{
    const body=route.request().postDataJSON();
    if(body.kind==='pause'){
      stops.push(body.id);
      await gate;
    }
    await route.continue();
  });
  await withLocalModel(page,info,(messages,response)=>{
    requests.push(messages);
    response.writeHead(200,{'Content-Type':'text/event-stream'});
    const event=(delta,finish_reason=null)=>'data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n';
    const ask=end==='question' && requests.length===1;
    const tool={index:0,id:'case',type:'function',function:{name:'ask_user',
      arguments:JSON.stringify({question:'Какой вариант?',options:['Один','Два']})}};
    response.write(event({role:'assistant',content:'См. source.txt:2 для примера. '}));
    send=()=>response.end((ask?event({tool_calls:[tool]}):'')+event({},ask?'tool_calls':'stop')+'data: [DONE]\n\n');
    if(requests.length>1)send();
  },async({cwd,ready})=>{
    writeFileSync(resolve(cwd,'source.txt'),'a\nlocal preview only\n');
    const input=page.getByLabel('Задача',{exact:true}), dialog=panel(page);
    await input.fill('Приведи пример');
    await input.press('Enter');
    const link=page.locator('article.delta button.source').first();
    await expect(link).toBeVisible();
    await expect(page.locator('.info')).toContainText('Память · чтение не включено для задачи');
    if(end==='pause'){
      await page.keyboard.press('Control+Shift+F');
      await row(dialog,'source.txt').click();
    }else await link.click();
    await expect(dialog.locator('pre')).toContainText('local preview only');
    await expect(dialog.getByRole('button',{name:'Править',exact:true})).toHaveCount(0);
    await expect(dialog.getByRole('button',{name:'Выбрать строки для задачи'})).toHaveCount(0);
    await dialog.getByText('История изменений').click();
    await expect(dialog).toContainText('Нет записей для этого файла');
    if(end==='question'){
      await dialog.getByRole('button',{name:'Контрольные точки',exact:true}).click();
      await expect(dialog).toContainText('В проекте пока нет контрольных точек');
      send();
      await expect(dialog).toHaveCount(0);
      await expect(page.locator('header .path')).toBeDisabled();
      await expect(page.locator('.answer textarea')).toBeFocused();
      await page.getByRole('button',{name:'Два',exact:true}).click();
    }else if(end==='answer'){
      send();
      await ready();
      await expect(dialog.locator('pre')).toBeVisible();
      await dialog.getByRole('button',{name:'Контрольные точки',exact:true}).click();
      await expect(dialog).toContainText('В проекте пока нет контрольных точек');
      expect(files.at(-1)).not.toBe(files[0]);
      await page.keyboard.press('Escape');
    }else{
      await page.keyboard.press('Escape');
      await page.keyboard.press('Escape');
      await expect(dialog).toHaveCount(0);
      expect(stops).toHaveLength(0);
      await input.fill('черновик');
      await page.keyboard.press('Escape');
      await expect(input).toHaveValue('черновик');
      await input.fill('');
      await page.keyboard.press('Escape');
      try{
        await expect(page.locator('.controls [role=status]')).toHaveText('Отправка паузы…');
        await page.keyboard.press('Escape');
        await expect(page.getByRole('button',{name:'Пауза',exact:true})).toBeDisabled();
      }finally{release()}
      await ready();
      expect(stops).toEqual([files[0]]);
    }
    await ready();
    expect(JSON.stringify(requests)).not.toContain('local preview only');
    await expect(page.locator('.feed')).not.toContainText('local preview only');
    if(end==='answer'){
      await input.fill('/memory activity');
      await input.press('Enter');
      const history=page.getByRole('dialog',{name:'История памяти'});
      await expect(history).toContainText('Без прямого подключения (L0) · чтение не включено для задачи');
      await page.keyboard.press('Escape');
      await expect(history).toHaveCount(0);
      await ready();
    }
  },{script:true});
});

for(const open of [false,true])test('project activity follows a real read and edit in '+(open?'preview':'list'),async({page},info)=>{
  const reads=[];
  let step=0,send;
  const path='note.txt';
  page.on('request',req=>{
    if(req.url().endsWith('/api/workspace'))reads.push(req.postDataJSON().action);
  });
  await withLocalModel(page,info,(_,response)=>{
    step++;
    const tool=(name,args)=>({index:0,id:'case'+step,type:'function',function:{name,arguments:JSON.stringify(args)}});
    if(step===1)return tool('read',{path});
    response.writeHead(200,{'Content-Type':'text/event-stream'});
    const event=(delta,finish_reason=null)=>'data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n';
    response.write(event({role:'assistant'}));
    if(step===2)send=()=>response.end(event({tool_calls:[tool('edit',{path,old:'original',new:'saved'})]})+
      event({},'tool_calls')+'data: [DONE]\n\n');
    else send=()=>response.end(event({content:'Готово'})+event({},'stop')+'data: [DONE]\n\n');
  },async({cwd,ready})=>{
    writeFileSync(resolve(cwd,path),'original');
    await page.getByLabel('Задача',{exact:true}).fill('Прочитай note.txt и замени original на saved');
    await page.getByLabel('Отправить',{exact:true}).click();
    await expect.poll(()=>step).toBe(2);
    await page.locator('header .path').click();
    const dialog=panel(page), item=row(dialog,path);
    await expect(dialog).toContainText('Прочитан · '+path);
    await expect(item).toHaveClass(/fx-notice/);
    await expect(item.locator('.fx-access')).toHaveText('Прочитан');
    if(open){
      await item.click();
      await expect(dialog.locator('pre')).toHaveText('original');
    }
    const before=reads.slice();
    send();
    await expect.poll(()=>step,{timeout:15000}).toBe(3);
    await expect(dialog).toContainText('Записан · '+path);
    expect(reads).toEqual(before);
    if(open){
      await expect(dialog.locator('.fx-head p')).toContainText('Файл изменён');
      await expect(dialog.locator('pre')).toHaveText('original');
      await dialog.getByLabel('Обновить файл').click();
    }else{
      await expect(item).toHaveClass(/fx-notice/);
      await expect(item.locator('.fx-access')).toHaveText('Записан');
      await expect(item.locator('.fx-size')).toHaveText('Изменён');
      await page.screenshot({path:info.outputPath('activity.png')});
      expect(reads).not.toContain('preview');
      await item.click();
    }
    await expect(dialog.locator('pre')).toHaveText('saved');
    await expect(dialog.locator('.fx-head p')).toContainText('5 Б');
    await expect(dialog.locator('.fx-head')).toHaveClass(/fx-notice/);
    send();
    await ready();
    await expect(dialog.locator('.fx-head')).not.toHaveClass(/fx-notice/);
    await expect(dialog).not.toContainText('Записан · '+path);
    await dialog.getByRole('button',{name:'Закрыть окно (Esc)'}).click();
  },{script:true});
});

test('Git filters current visible files, leaves the index alone and refuses configured drivers',async({page},info)=>{
  test.setTimeout(40000);
  const cwd=info.outputPath('workspace');
  mkdirSync(resolve(cwd,'Вложено'),{recursive:true});
  const env=Object.fromEntries(Object.entries(process.env).filter(([k])=>!/^GIT_/i.test(k)));
  const git=(...args)=>execFileSync('git',['-c','user.name=Tester','-c','user.email=test@example.invalid',
    '-c','commit.gpgsign=false','-c','core.hooksPath='+info.outputPath('empty-hooks'),...args],
    {cwd,windowsHide:true,env:{...env,GIT_CONFIG_NOSYSTEM:'1',GIT_CONFIG_GLOBAL:process.platform==='win32'?'NUL':'/dev/null'}});
  git('init','--quiet');
  const put=(name,data)=>writeFileSync(resolve(cwd,name),data);
  put('документ.txt','до');put('clean.txt','ok');put('Вложено/extra.md','a');
  put('Вложено/[e].txt','one');put('Вложено/e.txt','one');
  git('--literal-pathspecs','add','--','Вложено/[e].txt','Вложено/e.txt');
  git('add','--','документ.txt','clean.txt','Вложено/extra.md');
  git('commit','--quiet','-m','base');
  const first=git('rev-parse','HEAD').toString().trim();
  put('Вложено/[e].txt','two');
  git('--literal-pathspecs','add','--','Вложено/[e].txt');
  git('commit','--quiet','-m','Исправление <em>текста</em>','-m','private body');
  const second=git('rev-parse','HEAD').toString().trim();
  put('Вложено/e.txt','two');
  git('add','--','Вложено/e.txt');
  git('commit','--quiet','-m','other path');
  put('документ.txt','после');put('staged.txt','index');put('partial.txt','1');
  git('add','--','staged.txt','partial.txt');
  put('partial.txt','2');put('Вложено/extra.md','b');put('без учёта.txt','new');
  put('private.key','hidden');put('.hidden.txt','hidden');
  const index=()=>readFileSync(resolve(cwd,'.git/index'));
  const original=index(), replies=[];
  const lookups=[];
  let calls=0;
  page.on('response',async res=>{
    if(res.url().endsWith('/api/workspace')&&res.request().postDataJSON().action==='commits')
      lookups.push(await res.json());
    if(res.url().endsWith('/api/workspace')&&res.request().postDataJSON().action==='status')
      replies.push(await res.json());
  });
  await withLocalModel(page,info,(...args)=>{calls++;return offline(...args)},async()=>{
    const dialog=panel(page);
    await page.keyboard.press('Control+Shift+f');
    const filter=dialog.getByRole('button',{name:'Изменения Git · 4'});
    await expect(filter).toBeEnabled();
    await expect(row(dialog,'документ.txt')).toContainText('Изменён');
    await expect(row(dialog,'partial.txt')).toContainText('Индекс и правки');
    await expect(row(dialog,'staged.txt')).toContainText('В индексе');
    await expect(row(dialog,'без учёта.txt')).toContainText('Новый');
    await expect(row(dialog,'clean.txt').locator('.fx-git')).toHaveCount(0);
    expect(replies[0].statuses.map(([name])=>name).sort()).toEqual(['документ.txt','partial.txt','staged.txt','без учёта.txt'].sort());
    await filter.click();
    await expect(dialog.locator('.fx-row')).toHaveCount(4);
    await page.screenshot({path:info.outputPath('git.png')});
    await row(dialog,'partial.txt').click();
    await expect(dialog.locator('pre')).toHaveText('2');
    const commits=dialog.getByRole('button',{name:'Коммиты Git',exact:true});
    const entries=dialog.locator('.fx-history');
    await expect(commits).toBeVisible();
    expect(lookups).toHaveLength(0);
    await commits.click();
    await expect(entries).toContainText('нет коммитов');
    await page.keyboard.press('Escape');
    await expect(filter).toHaveAttribute('aria-pressed','true');
    await expect(row(dialog,'partial.txt')).toBeFocused();
    await expect(dialog.locator('.fx-row')).toHaveCount(4);
    await dialog.getByLabel('Найти в папке').fill('док');
    await expect(dialog.locator('.fx-row')).toHaveCount(1);
    await page.keyboard.press('Escape');
    await page.setViewportSize({width:390,height:844});
    await page.keyboard.press('Control+Shift+f');
    await row(dialog,'Вложено').click();
    await expect(row(dialog,'extra.md')).toContainText('Изменён');
    await expect(dialog.getByRole('button',{name:'Изменения Git · 1'})).toBeEnabled();
    await row(dialog,'[e].txt').click();
    await commits.click();
    await expect(entries).toContainText('Исправление <em>текста</em>');
    await expect(entries.locator('em')).toHaveCount(0);
    await expect(entries).toContainText('base');
    await expect.poll(()=>lookups.length).toBe(2);
    expect(lookups[1].rows.map(r=>r.id)).toEqual([second,first]);
    expect(JSON.stringify(lookups[1])).not.toMatch(/other path|private body|example.invalid|Tester/);
    await expect(entries.getByRole('button',{name:'Скопировать хеш '+second})).toBeVisible();
    await page.screenshot({path:info.outputPath('commits.png')});
    expect(await entries.evaluate(el=>el.scrollWidth<=el.clientWidth)).toBe(true);
    expect(await dialog.evaluate(el=>el.scrollWidth<=el.clientWidth)).toBe(true);
    await dialog.getByRole('button',{name:'История изменений'}).click();
    await expect(entries).not.toContainText('Исправление');
    await page.keyboard.press('Escape');
    await page.keyboard.press('Escape');
    expect(index().equals(original)).toBe(true);
    git('config','filter.sample.clean','false');
    await page.keyboard.press('Control+Shift+f');
    await expect(dialog).toContainText('Git недоступен');
    await expect(row(dialog,'clean.txt')).toBeVisible();
    await row(dialog,'clean.txt').click();
    await commits.click();
    await expect(entries).toContainText('История Git недоступна');
    await page.keyboard.press('Escape');
    await page.keyboard.press('Escape');
    expect(calls).toBe(0);
  },{cwd});
});

test('open a source line directly from a reply without disclosing files to the model',async({page},info)=>{
  test.setTimeout(40000);
  const links=['Книга/Глава.md:120','Книга/Глава.md#L2','Книга/Глава.md:501','Книга/две главы.txt:2','нет.txt:1'];
  const reply=links[0]+', `'+links.slice(1).join('` и `')+'`\n\n'+
    '`../secret.md:1` `/tmp/secret.txt:1` `C:\\private.txt:2` `https://test.dev:1` '+
    '[read.md:3](https://example.org)\n\n```text\nblock.txt:8\n```';
  const reads=[];
  let calls=0;
  page.on('request',req=>{if(req.url().endsWith('/api/workspace'))reads.push(req.postDataJSON().path)});
  await withLocalModel(page,info,(_,response)=>{
    calls++;
    response.writeHead(200,{'Content-Type':'text/event-stream'});
    response.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta:{role:'assistant',content:reply},finish_reason:null}]})+'\n\n');
    response.end('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta:{},finish_reason:'stop'}]})+'\n\ndata: [DONE]\n\n');
  },async({cwd,ready})=>{
    const folder=resolve(cwd,'Книга');
    mkdirSync(folder);
    const lines=Array.from({length:200},(_,i)=>'Текст строки '+(i+1));
    lines[0]='# Название';
    lines[119]='Нужная строка · начало новой главы';
    lines[196]='<script>window.injected=true</script>';
    writeFileSync(resolve(folder,'Глава.md'),lines.join('\r\n'));
    writeFileSync(resolve(folder,'две главы.txt'),'a\rb');
    writeFileSync(resolve(folder,'SKILL.md'),'Описание');
    const input=page.getByLabel('Задача',{exact:true}), dialog=panel(page);
    await input.fill('Перечисли ссылки');
    await input.press('Enter');
    await ready();
    const jump=page.locator('article.delta button.source');
    await expect(jump).toHaveText(links);
    expect(reads).toEqual([]);
    await input.fill('Черновик');
    await jump.first().click();
    const mark=dialog.locator('pre mark');
    await expect(mark).toHaveText(lines[119]);
    await expect(mark).toBeInViewport();
    await expect(dialog.locator('.fx-tree .fx-name[aria-current]')).toHaveText('Книга');
    await expect(dialog.locator('pre')).toHaveText(lines.join('\n'),{useInnerText:true});
    await expect(dialog.locator('script')).toHaveCount(0);
    await page.screenshot({path:info.outputPath('source.png')});
    await dialog.getByText('С разметкой',{exact:true}).click();
    await expect(dialog.getByRole('heading',{name:'Название'})).toBeVisible();
    await dialog.getByText('Исходник',{exact:true}).click();
    await expect(mark).toBeInViewport();
    await page.keyboard.press('Escape');
    await expect(row(dialog,'SKILL.md')).toContainText('Инструкции');
    await page.keyboard.press('Escape');
    await expect(input).toHaveValue('Черновик');
    await page.setViewportSize({width:390,height:844});
    for(const [i,target] of [[1,lines[1]],[2,'Строки 501 нет'],[3,'b'],[4,'Файл недоступен']]){
      await jump.nth(i).click();
      if(i===2||i===4)await expect(dialog).toContainText(target);
      else await expect(mark).toHaveText(target);
      await dialog.getByRole('button',{name:'Закрыть окно (Esc)'}).click();
    }
    await page.reload();
    await ready();
    await jump.nth(1).click();
    await expect(mark).toHaveText(lines[1]);
    const pick=dialog.getByRole('button',{name:'Выбрать строки для задачи'});
    await pick.click();
    const excerpts=page.getByRole('dialog',{name:'Фрагмент файла'});
    await expect(excerpts.getByRole('textbox')).toHaveValue('2');
    await expect(excerpts.locator('pre')).toHaveText(lines[1]);
    await page.keyboard.press('Escape');
    await expect(excerpts).toHaveCount(0);
    await expect(mark).toBeVisible();
    await pick.click();
    await excerpts.getByRole('button',{name:'Приложить строки'}).click();
    await expect(dialog).toHaveCount(0);
    await expect(input).toBeFocused();
    await expect(page.locator('.composer .attachment pre')).toHaveText(lines[1]);
    await page.getByText('Убрать файл',{exact:true}).click();
    expect(reads.every(p=>['','Книга','Книга/Глава.md','Книга/две главы.txt'].includes(p))).toBe(true);
    expect(calls).toBe(1);
  });
});

test('attach only selected visible text with a click or Ctrl+Enter before sending',async({page},info)=>{
  let requests=0;
  await withLocalModel(page,info,()=>{requests++},async({cwd})=>{
    const text='prefix\r\nпервая 🌲\r\nи ещё\r\nsuffix';
    const wanted='первая 🌲\r\nи ещё';
    writeFileSync(resolve(cwd,'example.txt'),text);
    writeFileSync(resolve(cwd,'example.md'),'# Ответ\n\nСравнить **только это** с заголовком.');
    writeFileSync(resolve(cwd,'limit.txt'),'Ф'.repeat(4097));
    const field=page.getByLabel('Задача',{exact:true});
    const draft='Объясни фрагмент';
    await field.fill(draft);
    const dialog=panel(page);
    const open=async name=>{
      await page.keyboard.press('Control+Shift+F');
      await row(dialog,name).click();
      await expect(dialog.getByRole('button',{name:'Выбрать строки для задачи'})).toBeVisible();
    };
    const select=async (selector,part)=>{
      await dialog.locator(selector).evaluate((node,part)=>{
        const range=document.createRange(),selection=window.getSelection();
        if(part){
          const first=node.firstChild, offset=first.data.indexOf(part);
          range.setStart(first,offset);
          range.setEnd(first,offset+part.length);
        }else range.selectNodeContents(node);
        selection.removeAllRanges();
        selection.addRange(range);
      },part);
      await expect(dialog.getByRole('button',{name:/Вложить выделенное/})).toBeVisible();
    };
    const attached=page.locator('.composer .attachment pre');
    await open('example.txt');
    await select('.fx-stage pre',wanted);
    await dialog.getByRole('button',{name:/Вложить выделенное/}).click();
    await expect(dialog).toHaveCount(0);
    expect(await attached.textContent()).toBe(wanted);
    await expect(field).toBeFocused();
    await page.getByText('Убрать файл',{exact:true}).click();
    await page.setViewportSize({width:390,height:844});
    await open('limit.txt');
    await select('.fx-stage pre');
    await page.keyboard.press('Control+Enter');
    await expect(dialog.getByRole('alert')).toContainText('8 КиБ');
    await expect(attached).toHaveCount(0);
    await page.keyboard.press('Escape');
    await row(dialog,'example.md').click();
    await select('.fx-stage .md strong');
    await page.keyboard.press('Control+Enter');
    await expect(dialog).toHaveCount(0);
    expect(await attached.textContent()).toBe('только это');
    await expect(field).toHaveValue(draft);
    expect(requests).toBe(0);
    await page.getByText('Убрать файл',{exact:true}).click();
    await expect(field).toHaveValue(draft);
  });
});

test('project files, thumbnails, text, media and metadata stay out of chat',async({page},info)=>{
  let calls=0,id;
  let thumbs=0;
  page.on('request',req=>{
    if(req.url().endsWith('/api/workspace')&&req.postDataJSON().action==='thumbnail')thumbs++;
  });
  const errors=[];
  page.on('pageerror',e=>errors.push(e.message));
  page.on('request',req=>{if(req.url().endsWith('/api/workspace'))id=req.postDataJSON().id});
  await withLocalModel(page,info,(...args)=>{calls++;return offline(...args)},async({cwd})=>{
    const dir=resolve(cwd,'Книга');
    mkdirSync(resolve(dir,'Главы'),{recursive:true});
    mkdirSync(resolve(cwd,'Словари'));
    writeFileSync(resolve(dir,'План.md'),'# Введение\n\n- Глава 1\n- Глава 2');
    writeFileSync(resolve(dir,'текст.txt'),'<script>window.injected=true</script>');
    writeFileSync(resolve(dir,'данные.bin'),Buffer.from([0,2,255]));
    writeFileSync(resolve(dir,'private.key'),'blocked');
    writeFileSync(resolve(dir,'.env'),'blocked');
    writeFileSync(resolve(dir,'fake.jpg'),'<html>text</html>');
    const outside=info.outputPath('outside');
    mkdirSync(outside);
    writeFileSync(resolve(outside,'outside.txt'),'outside content');
    linkSync(resolve(outside,'outside.txt'),resolve(dir,'linked.txt'));
    symlinkSync(outside,resolve(dir,'junction'),process.platform==='win32'?'junction':'dir');
    await media(page,dir);
    const input=page.getByLabel('Задача',{exact:true}), dialog=panel(page);
    await input.fill('Не потерять черновик');
    const before=await page.locator('.feed').innerText();
    await page.getByRole('button',{name:'Файлы',exact:true}).click();
    await dialog.locator('.fx-tree').getByRole('button',{name:'Книга',exact:true}).click();
    await expect(dialog).not.toContainText('private.key');
    await expect(dialog).not.toContainText('.env');
    await expect(dialog).not.toContainText('junction');
    const photo=row(dialog,'обложка.png');
    await expect.poll(()=>photo.locator('img').evaluate(img=>img.naturalWidth)).toBe(160);
    const beforeSort=thumbs;
    const loaded=await photo.locator('img').getAttribute('src');
    const sort=dialog.getByLabel('Сортировка файлов');
    await sort.selectOption({label:'Сначала новые'});
    await sort.selectOption({label:'По имени'});
    await expect(photo.locator('img')).toHaveAttribute('src',loaded);
    expect(thumbs).toBe(beforeSort);
    await page.screenshot({path:info.outputPath('files.png')});
    await photo.click();
    await expect(dialog.locator('.fx-stage img')).toHaveAttribute('src',/^blob:/);
    await page.keyboard.press('Escape');
    await row(dialog,'ролик.webm').click();
    await expect.poll(()=>dialog.locator('video[controls]').evaluate(el=>el.videoWidth)).toBe(160);
    await page.keyboard.press('Escape');
    await row(dialog,'данные.bin').click();
    await expect(dialog).toContainText('Двоичный файл');
    await page.keyboard.press('Escape');
    await row(dialog,'linked.txt').click();
    await expect(dialog).toContainText('Предпросмотр недоступен');
    await page.keyboard.press('Escape');
    await row(dialog,'текст.txt').click();
    await expect(dialog.locator('pre')).toHaveText('<script>window.injected=true</script>');
    expect(await page.evaluate(()=>window.injected)).toBeUndefined();
    await page.keyboard.press('Escape');
    await dialog.getByLabel('Найти в папке').fill('план');
    await page.keyboard.press('Enter');
    await expect(dialog.locator('.fx-head')).toContainText('План.md');
    await expect(dialog.locator('.fx-stage')).toContainText('Глава 2');
    await expect(dialog.locator('.md').getByRole('heading')).toHaveText('Введение');
    await dialog.getByText('История изменений').click();
    await expect(dialog).toContainText('Нет записей для этого файла');
    await dialog.getByText('Исходник').click();
    await expect(dialog.locator('pre')).toContainText('# Введение');
    await page.keyboard.press('Escape');
    await expect(dialog.getByLabel('Найти в папке')).toHaveValue('план');
    await page.keyboard.press('Escape');
    await expect(dialog).toHaveCount(0);
    await expect(input).toHaveValue('Не потерять черновик');
    expect(await page.locator('.feed').innerText()).toBe(before);
    const codes=await page.evaluate(async id=>{
      const result=[];
      for(const path of ['../outside/outside.txt','Книга/.env','Книга/private.key','C:/Windows','Книга/junction/outside.txt']){
        const res=await fetch('/api/workspace',{method:'POST',headers:{'X-ZeroAgent':sessionStorage.getItem('zeroagent')},body:JSON.stringify({id,path,action:'preview'})});
        result.push(res.ok?(await res.json()).unavailable:res.status);
      }
      return result;
    },id);
    expect(codes).toEqual([400,400,400,400,true]);
    expect(calls).toBe(0);
    expect(errors).toEqual([]);
  });
});

test('find a file anywhere in the project by name or path, including on mobile',async({page},info)=>{
  let calls=0;
  const reads=[];
  page.on('request',req=>{
    if(req.url().endsWith('/api/workspace'))reads.push(req.postDataJSON().action);
  });
  await withLocalModel(page,info,(...args)=>{calls++;return offline(...args)},async({cwd})=>{
    for(const dir of ['Архив','Книга','.hidden','skip']){
      mkdirSync(resolve(cwd,dir));
      writeFileSync(resolve(cwd,dir,'План главы.txt'),dir);
    }
    writeFileSync(resolve(cwd,'.gitignore'),'skip/\n');
    writeFileSync(resolve(cwd,'План.key'),'private');
    const outside=info.outputPath('outside-find');
    mkdirSync(outside);
    writeFileSync(resolve(outside,'План.txt'),'outside');
    symlinkSync(outside,resolve(cwd,'link'),process.platform==='win32'?'junction':'dir');
    const draft=page.getByLabel('Задача',{exact:true});
    await draft.fill('Сохранить вопрос');
    await page.keyboard.press('Control+Shift+f');
    const dialog=panel(page), local=dialog.getByLabel('Найти в папке');
    await local.fill('план');
    await expect(dialog.getByText('Искать во всём проекте')).toBeVisible();
    await local.press('Control+Enter');
    const finder=page.locator('dialog.finder'), files=finder.locator('section button');
    await expect(files).toHaveCount(2);
    await expect(files.first()).toContainText('Архив/');
    await expect(files.last()).toContainText('Книга/');
    expect(reads).not.toContain('preview');
    await page.keyboard.press('Escape');
    await expect(finder).toHaveCount(0);
    await expect(local).toHaveValue('план');
    await page.setViewportSize({width:390,height:810});
    await dialog.getByLabel('Найти файл во всём проекте').click();
    await expect(files).toHaveCount(2);
    await page.screenshot({path:info.outputPath('finder.png')});
    await page.keyboard.press('ArrowDown');
    await page.keyboard.press('Enter');
    await expect(dialog.locator('pre')).toHaveText('Книга');
    await page.keyboard.press('Escape');
    await expect(row(dialog,'План главы.txt')).toBeVisible();
    await dialog.getByLabel('Найти файл во всём проекте').click();
    const input=finder.getByLabel('Найти по имени или пути');
    await input.fill('Архив\\план');
    await expect(files).toHaveCount(1);
    await expect(files.first()).toContainText('Архив/');
    await input.fill('../');
    await expect(finder).toContainText('Совпадений нет');
    writeFileSync(resolve(cwd,'AGENTS.md'),'changed');
    await input.fill('ГЛАВЫ');
    await expect(finder).toHaveCount(0);
    await expect(dialog).toContainText('Проверьте доверие');
    await page.keyboard.press('Escape');
    await expect(draft).toHaveValue('Сохранить вопрос');
    expect(calls).toBe(0);
    expect(reads.filter(r=>r==='preview')).toHaveLength(1);
  });
});

test('project search caps the results and discards a late response after Esc',async({page},info)=>{
  let previews=0, release, started;
  const gate=new Promise(resolve=>{release=resolve});
  const sent=new Promise(resolve=>{started=resolve});
  await withLocalModel(page,info,offline,async({cwd})=>{
    mkdirSync(resolve(cwd,'Примеры'));
    for(let i=0;i<83;i++)writeFileSync(resolve(cwd,'Примеры',`part${i}.txt`),'текст');
    await page.route('**/api/workspace',async route=>{
      const body=route.request().postDataJSON();
      if(body.action==='preview')previews++;
      if(body.action==='find' && body.path==='part2'){
        const data=await route.fetch();
        started();
        await gate;
        await route.fulfill({response:data}).catch(()=>{});
      }else await route.continue();
    });
    try{
      await page.keyboard.press('Control+Shift+f');
      const dialog=panel(page), local=dialog.getByLabel('Найти в папке');
      await local.fill('part');
      await dialog.getByText('Искать во всём проекте').click();
      const finder=page.locator('dialog.finder'), input=finder.getByLabel('Найти по имени или пути');
      await expect(finder.locator('section button')).toHaveCount(80);
      await expect(finder).toContainText('Уточните запрос');
      await input.fill('part2');
      await input.press('Enter');
      await sent;
      await page.keyboard.press('Escape');
      await expect(finder).toHaveCount(0);
      release();
      await expect(local).toHaveValue('part');
      await local.press('Control+Enter');
      await input.fill('part74');
      await expect(finder.locator('section button')).toHaveCount(1);
      await expect(finder.locator('section button')).toContainText('part74.txt');
      expect(previews).toBe(0);
      await page.keyboard.press('Escape');
      await expect(finder).toHaveCount(0);
      await page.keyboard.press('Escape');
      await expect(dialog).toHaveCount(0);
    }finally{release()}
  });
});

test('trust is checked again for each preview',async({page},info)=>{
  await withLocalModel(page,info,offline,async({cwd,ready})=>{
    writeFileSync(resolve(cwd,'doc.txt'),'protected text');
    await page.keyboard.press('Control+Shift+f');
    const dialog=panel(page);
    await expect(row(dialog,'doc.txt')).toBeVisible();
    writeFileSync(resolve(cwd,'AGENTS.md'),'changed');
    await row(dialog,'doc.txt').click();
    await expect(dialog).toContainText('Проверьте доверие');
    await expect(dialog).not.toContainText('protected text');
    await dialog.getByText('Проверить доверие').click();
    await expect(page.locator('.answer')).toContainText('Доверять');
    await page.keyboard.press('Escape');
    await ready();
  });
});

test('replay saved changes across files on desktop and phone without reading them again',async({page},info)=>{
  let step=0;
  const reads=[];
  await withLocalModel(page,info,(_,response)=>{
    step++;
    const args=step===1?{path:'a.txt',old:'',new:'первая строка\n'}:{path:'b.md',old:'вчера',new:'<img src=x>'};
    if(step===2)return {index:0,id:'read2',type:'function',function:{name:'read',arguments:JSON.stringify({path:'b.md'})}};
    if(step<=3)return {index:0,id:'edit'+step,type:'function',function:{name:'edit',arguments:JSON.stringify(args)}};
    response.writeHead(200,{'Content-Type':'text/event-stream'});
    const done=JSON.stringify({model:'fixture',choices:[{index:0,delta:{role:'assistant',content:'Готово'},finish_reason:'stop'}]});
    response.end('data: '+done+'\n\ndata: [DONE]\n\n');
  },async({cwd,ready})=>{
    writeFileSync(resolve(cwd,'b.md'),'вчера\n');
    const input=page.getByLabel('Задача',{exact:true}), dialog=panel(page);
    await input.fill('Создай a.txt и замени вчера в b.md');
    await input.press('Enter');
    await expect.poll(()=>step,{timeout:15000}).toBe(4);
    await ready();
    expect(readFileSync(resolve(cwd,'b.md'),'utf8')).toContain('<img src=x>');
    writeFileSync(resolve(cwd,'a.txt'),'посторонний текст');
    const replay=page.getByRole('dialog',{name:'Правки запуска'});
    page.on('request',req=>{
      if(req.url().endsWith('/api/workspace'))reads.push(req.postDataJSON().action);
    });
    for(const width of [1220,390]){
      await page.setViewportSize({width,height:820});
      await page.keyboard.press('Control+Shift+F');
      await row(dialog,'a.txt').click();
      await expect(dialog.locator('pre')).toHaveText('посторонний текст');
      await dialog.getByText('История изменений').click();
      const open=dialog.getByRole('button',{name:'Показать правку'});
      await expect(open).toBeVisible({timeout:3000});
      reads.length=0;
      await open.click();
      await expect(replay).toContainText('1 из 2');
      await expect(replay).toContainText('a.txt');
      await expect(replay).toContainText('+первая строка');
      await expect(replay).not.toContainText('посторонний текст');
      await page.keyboard.press('ArrowRight');
      await expect(replay).toContainText('b.md');
      await expect(replay).toContainText('edit · +1 −1');
      await expect(replay).toContainText('-вчера');
      await expect(replay).toContainText('+<img src=x>');
      await expect(replay.locator('img')).toHaveCount(0);
      await expect(replay.getByRole('button',{name:'Следующая правка'})).toBeDisabled();
      expect(await replay.evaluate(n=>n.scrollWidth<=n.clientWidth)).toBe(true);
      await page.screenshot({path:info.outputPath('replay-'+width+'.png')});
      await replay.getByRole('button',{name:'Предыдущая правка'}).click();
      await expect(replay).toContainText('a.txt');
      await page.keyboard.press('Escape');
      await expect(replay).toHaveCount(0);
      await expect(open).toBeVisible();
      await expect(open).toBeFocused();
      expect(reads).toEqual(['replay','replay','replay']);
      if(width!==390){
        await page.keyboard.press('Escape');
        await expect(row(dialog,'a.txt')).toBeVisible();
        await dialog.getByRole('button',{name:'Контрольные точки'}).click();
        await dialog.getByRole('button',{name:'Сравнить b.md'}).first().click();
        const diff=page.getByRole('dialog',{name:'Сравнение со снимком'});
        await expect(diff.locator('.fx-plus')).toContainText('вчера');
        await expect(diff.locator('.fx-minus')).toContainText('<img src=x>');
        await expect(diff.locator('img')).toHaveCount(0);
        await page.screenshot({path:info.outputPath('compare-agent.png')});
        await page.keyboard.press('Escape');
        await page.screenshot({path:info.outputPath('compare-list.png')});
        await page.keyboard.press('Escape');
        await expect(dialog).toHaveCount(0);
        continue;
      }
      if(width===390){
        writeFileSync(resolve(cwd,'AGENTS.md'),'changed');
        await open.click();
        await expect(replay).toContainText('Доступ к проекту закрыт');
        await expect(replay).not.toContainText('первая строка');
        await page.keyboard.press('Escape');
      }
      await page.keyboard.press('Escape');
      if(width===390)await expect(dialog).toContainText('Проверьте доверие');
      else await expect(row(dialog,'a.txt')).toBeVisible();
      await page.keyboard.press('Escape');
      await expect(dialog).toHaveCount(0);
    }
    expect(step).toBe(4);
  },{script:true});
});

test('a real edit appears in local history and creates a checkpoint outside chat',async({page},info)=>{
  const path='created.txt';
  const create={index:0,id:'edit',type:'function',function:{name:'edit',arguments:JSON.stringify({path,old:'',new:'saved'})}};
  await withLocalModel(page,info,()=>create,async({cwd,ready})=>{
    const input=page.getByLabel('Задача',{exact:true}), dialog=panel(page);
    await input.fill('Создай created.txt с текстом saved');
    await input.press('Enter');
    await expect.poll(()=>existsSync(resolve(cwd,path)),{timeout:12000}).toBe(true);
    await ready();
    await input.fill('/files');
    await input.press('Enter');
    await row(dialog,path).click();
    await dialog.getByText('История изменений').click();
    await expect(dialog.locator('.fx-history code')).toContainText('Запуск');
    const before=await page.locator('.feed').innerText();
    await dialog.getByRole('button',{name:'Найти снимок'}).first().click();
    await expect(dialog.locator('.fx-point .fx-changed')).toHaveText(path);
    await expect(dialog.locator('.fx-point time')).toBeVisible();
    const checkpoint=await dialog.locator('.fx-point code').textContent();
    await page.keyboard.press('Escape');
    await expect(dialog.locator('.fx-stage')).toHaveText('saved');
    await expect(dialog.locator('.fx-history code').first()).toBeVisible();
    await dialog.getByRole('button',{name:'Контрольные точки'}).click();
    await expect(dialog.locator('.fx-point').first()).toContainText(/Копия файлов|Снимок Git/);
    const search=dialog.getByLabel('Найти по файлу, номеру или коммиту');
    await search.fill('MISSING.txt');
    await expect(dialog).toContainText('Нет совпадений');
    await search.fill('CREATED');
    await expect(dialog.locator('.fx-point code').first()).toHaveText(checkpoint);
    await page.screenshot({path:info.outputPath('checkpoints.png')});
    await page.keyboard.press('Escape');
    await expect(dialog).toHaveCount(0);
    expect(await page.locator('.feed').innerText()).toBe(before);
  });
});
