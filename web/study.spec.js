import {test, expect} from '@playwright/test';
import {writeFileSync, readFileSync, readdirSync, existsSync, mkdirSync, linkSync, symlinkSync, unlinkSync} from 'node:fs';
import {resolve} from 'node:path';
import {pathToFileURL} from 'node:url';
import {execFileSync} from 'node:child_process';
import {createHash} from 'node:crypto';
import {withLocalModel} from './test-model.js';

test('S2 compares claims across 250 sources and preserves exact evidence',async({page},info)=>{
  let requests=0;
  await withLocalModel(page,info,(_,response)=>{requests++;response.writeHead(500).end();},async({cwd,home})=>{
    const dir=resolve(cwd,'.zero-agent/work/studies');
    const input=resolve(cwd,'specs.jsonl');
    const docs=Array.from({length:250},(_,i)=>({
      source:'doc-'+(i+1),
      text:'private-body\nСрок: '+(i===249?'2029':'2028')+'\nНагрузка: 120\nПримечание: </pre><img src=x>'
    }));
    writeFileSync(input,docs.map(d=>JSON.stringify(d)).join('\n'));
    const feed=page.locator('.feed');
    const send=async command=>{
      const count=await page.locator('.accepted').count();
      await page.getByLabel('Задача',{exact:true}).fill(command);
      await page.getByLabel('Отправить',{exact:true}).click();
      await expect(page.locator('.accepted')).toHaveCount(count+1);
      await expect(page.locator('.badge')).toHaveText('Готов к работе',{timeout:15000});
    };
    await send('/mode plan');
    await send('/study specs.jsonl | Срок');
    await expect(feed).toContainText('режим с правом записи');
    expect(existsSync(dir)).toBeFalsy();
    await send('/mode auto');
    await send('/study specs.jsonl | Срок = 2028 | Нагрузка = 12 | Допуск | Примечание');
    await expect(feed).toContainText('Проверено источников 250 из 250');
    await expect(feed).toContainText('Срок = 2028 — есть совпадение · конфликт значений (2)');
    await expect(feed).toContainText('2028 [doc-1#2]');
    await expect(feed).toContainText('2029 [doc-250#2]');
    await expect(feed).toContainText('Нагрузка = 12 — не подтверждено');
    await expect(feed).toContainText('Допуск · нет данных');
    await expect(feed).not.toContainText('private-body');
    await expect(feed.locator('img')).toHaveCount(0);
    const [id]=readdirSync(dir);
    await expect(feed).toContainText(id);
    const read=name=>readFileSync(resolve(dir,id,name),'utf8');
    const notes=read('notes.jsonl').trimEnd().split('\n').map(l=>JSON.parse(l));
    expect(notes).toHaveLength(250);
    const report=read('report.md');
    for(const [i,n] of notes.entries()) {
      expect(n.row).toBe(i+1);
      expect(n.source).toBe(docs[i].source);
      expect(n.fields['Допуск']).toEqual([]);
      for (const key of ['Срок','Нагрузка','Примечание']) {
        const [hit]=n.fields[key];
        expect(hit.quote).toBe(docs[i].text.split('\n')[hit.line-1]);
        expect(hit.quote).toBe(key+': '+hit.value);
        expect(report).toContain('['+n.source+'#'+hit.line+']');
      }
    }
    expect(report).toContain('2029   [doc-250#2]');
    expect(report).toContain('«Срок: 2029» [doc-250#2]');
    expect(report.match(/«Срок: 2028»/g)).toHaveLength(1);
    expect(report).not.toContain('private-body');
    const tab=await page.context().newPage();
    await tab.goto(pathToFileURL(resolve(dir,id,'report.html')).href);
    await expect(tab.locator('pre')).toContainText('2029   [doc-250#2]');
    await expect(tab.locator('pre')).toContainText('«Срок: 2029» [doc-250#2]');
    await expect(tab.locator('pre')).toContainText('</pre><img src=x>');
    await expect(tab.locator('img')).toHaveCount(0);
    await tab.close();
    await send('/study --until 3 specs.jsonl | Срок = 2029');
    await expect(feed).toContainText('Проверено источников 4 из 250');
    await expect(feed).toContainText('Остальные не учтены');
    await expect(feed).toContainText('Срок = 2029 — не подтверждено');
    expect(readdirSync(dir)).toHaveLength(2);
    expect(read('report.md')).toEqual(report);
    await send('/study ../specs.jsonl | Срок');
    expect(readdirSync(dir)).toHaveLength(2);
    const task=page.getByLabel('Задача',{exact:true});
    const chat=await feed.innerText();
    await task.fill('Следующая задача');
    let reads=0;
    page.on('request',req=>{
      if(req.url().endsWith('/api/workspace') && req.postDataJSON().action==='studies' && req.postDataJSON().path)reads++;
    });
    for(const width of [1220,390]){
      await page.setViewportSize({width,height:820});
      await page.keyboard.press('Control+Shift+F');
      const reports=page.getByRole('button',{name:'Отчёты',exact:true});
      const box=page.getByRole('dialog',{name:'Сверка источников'});
      const prev=reads;
      await reports.click();
      const rows=box.locator('.fx-point');
      await expect(rows).toHaveCount(2);
      await expect(rows.first()).toContainText('4 из 250');
      await expect(rows.last()).toContainText('250 из 250');
      expect(reads).toBe(prev);
      const open=rows.last().getByRole('button',{name:'Открыть'});
      await open.click();
      await expect(box.locator('.md')).toContainText('«Срок: 2029» [doc-250#2]');
      await expect(box.locator('.md')).toContainText('</pre><img src=x>');
      await expect(box.locator('img')).toHaveCount(0);
      expect(await box.locator('.md pre').evaluateAll(nodes=>nodes.length>0 && nodes.every(e=>e.scrollWidth<=e.clientWidth))).toBe(true);
      expect(reads).toBe(prev+1);
      await page.screenshot({path:info.outputPath('study-'+width+'.png')});
      expect(await box.evaluate(e=>e.scrollWidth<=e.clientWidth)).toBe(true);
      const event=page.waitForEvent('download');
      await box.getByText('Скачать Markdown').click();
      const download=await event;
      expect(readFileSync(await download.path(),'utf8')).toBe(report);
      await download.delete();
      await page.keyboard.press('Escape');
      await expect(open).toBeFocused();
      await page.screenshot({path:info.outputPath('study-list-'+width+'.png')});
      await page.keyboard.press('Escape');
      await expect(reports).toBeFocused();
      await page.keyboard.press('Escape');
      await expect(task).toHaveValue('Следующая задача');
    }
    expect(await feed.innerText()).toBe(chat);
    await task.fill('');
    if(process.env.BFG_TEST_OFFICE_PYTHON){
      const bin=process.env.BFG_TEST_BIN||'bfg';
      const env={...process.env,ZA_HOME:home,BFG_OFFICE_WORK:resolve('../target')};
      delete env.ZA_MEMORY_TOKEN;
      delete env.ZAM_TOKEN;
      execFileSync(bin,['skills','install','docs-office'],{cwd,input:'y\n',env,stdio:'pipe',timeout:15000});
      const pack=resolve(cwd,'.zero-agent/skills/docs-office/scripts/office.py');
      expect(readFileSync(pack,'utf8').replaceAll('\r\n','\n')).toBe(
        readFileSync(resolve('../examples/skills/docs-office/scripts/office.py'),'utf8').replaceAll('\r\n','\n'));
      const result=execFileSync(process.env.BFG_TEST_OFFICE_PYTHON,
        ['-I','-B','-X','utf8',pack,'study',id,'--out','export'],
        {cwd,encoding:'utf8',timeout:30000,env});
      const receipt=JSON.parse(result);
      expect(receipt.study).toBe(id);
      expect(receipt.source_sha256).toBe(createHash('sha256').update(report).digest('hex'));
      for(const file of ['report.docx','report.pdf']){
        const content=readFileSync(resolve(cwd,'export',file));
        expect(receipt.files[file]).toBe(createHash('sha256').update(content).digest('hex'));
        await info.attach(file,{body:content});
      }
      for(const png of receipt.previews['report.pdf']){
        await info.attach(png,{path:resolve(cwd,'export/preview',png),contentType:'image/png'});
      }
      console.log('verified report, sources and pages',docs.length,receipt.previews['report.pdf'].length);
    }
    expect(requests).toBe(0);
  });
});

test('study reader only serves canonical local reports while the project remains trusted',async({page},info)=>{
  await withLocalModel(page,info,(_,response)=>response.writeHead(500).end(),async({cwd})=>{
    const dir=resolve(cwd,'.zero-agent/work/studies');
    let query;
    page.on('request',req=>{
      if(req.url().endsWith('/api/workspace') && req.postDataJSON().action==='studies')query=req.postDataJSON();
    });
    await page.keyboard.press('Control+Shift+F');
    await page.getByRole('button',{name:'Отчёты',exact:true}).click();
    await expect(page.getByRole('dialog',{name:'Сверка источников'})).toContainText('Пока нет отчётов');
    expect(existsSync(dir)).toBeFalsy();
    const read=path=>page.evaluate(async data=>{
      const resp=await fetch('/api/workspace',{method:'POST',headers:{'X-ZeroAgent':sessionStorage.getItem('zeroagent')},body:JSON.stringify(data)});
      return resp.ok?resp.json():null;
    },{...query,path});
    const id='018f6d35-1306-7dc7-93d6-79fa257da2d7';
    const root=resolve(dir,id), file=resolve(root,'report.md');
    mkdirSync(root,{recursive:true});
    const valid='# Сверка источников\n\n    Проверено источников 1 из 1\n    Значение · 100 [doc-1#2]\n';
    writeFileSync(file,valid);
    expect((await read(id)).text).toBe(valid);
    for(const bad of [id.toUpperCase(),id.replaceAll('-',''),id+'/report.md',id+'/../'+id,'../notes.jsonl']){
      expect((await read(bad))?.text).toBeUndefined();
    }
    const alias=id.replace('1306','1307');
    symlinkSync(root,resolve(dir,alias),process.platform==='win32'?'junction':'dir');
    expect((await read(alias))?.text).toBeUndefined();
    const hard=resolve(cwd,'link.md');
    linkSync(file,hard);
    expect((await read(id))?.text).toBeUndefined();
    expect((await read('')).rows).toHaveLength(0);
    unlinkSync(hard);
    for(const invalid of ['private',valid+'<script>bad()</script>',valid+'    '+'a'.repeat(2*1024*1024)]){
      writeFileSync(file,invalid);
      expect((await read(id))?.text).toBeUndefined();
    }
    writeFileSync(file,valid);
    writeFileSync(resolve(cwd,'AGENTS.md'),'Review trust again');
    expect((await read(id))?.text).toBeUndefined();
    await page.keyboard.press('Escape');
    await page.keyboard.press('Escape');
  });
});
