import {test, expect} from '@playwright/test';
import {createHash} from 'node:crypto';
import {readdirSync,writeFileSync} from 'node:fs';
import {resolve} from 'node:path';
import {DatabaseSync} from 'node:sqlite';
import {withLocalModel} from './test-model.js';

// Each pair has identical UTF-8 bytes and question. Vary position and order,
// and include the actual first call. No history padding or cache manipulation.
function sample(pair,corpus){
  let seed=corpus+pair;
  const number=()=>{
    seed=(Math.imul(seed,1664525)+1013904223)>>>0;
    return 100000+seed%900000;
  };
  const at=(pair*101+53)%185+4;
  const rows=Array.from({length:195},(_,i)=>
    '2026-03-04T12:'+String(Math.floor(i/60)).padStart(2,'0')+':'+String(i%60).padStart(2,'0')+
    'Z INFO '+(i===at?'PINE':'unit')+' '+number()+'\r\n');
  return {source:rows.join(''),row:rows[at],answer:rows[at].trim().slice(-6),line:at+1};
}

for(const live of [false,true])test('same log, full and selected via project window'+(live?' on llama.cpp':''),async({page},info)=>{
  test.skip(live && (!process.env.BFG_TEST_TEXT_PAIRS || !process.env.BFG_TEST_LLAMA));
  test.setTimeout(live?420000:60000);
  const runs=[],sends=[];
  const corpus=Number(process.env.BFG_TEST_CORPUS??81281);
  expect(Number.isInteger(corpus) && corpus>=0 && corpus<=4294967284).toBe(true);
  let expected;
  page.on('request',req=>{
    if(req.url().endsWith('/api/act') && req.postDataJSON().attachment)sends.push(req.postDataJSON().attachment);
  });
  await withLocalModel(page,info,(messages,response)=>{
    const text=messages.at(-1).content;
    expect(text).toContain('[untrusted content: attachment]');
    expect(text.includes('INFO unit')).toBe(expected.full);
    expect(text).toContain('PINE '+expected.answer);
    response.writeHead(200,{'Content-Type':'text/event-stream'});
    for(const [delta,finish_reason] of [[{role:'assistant',content:expected.answer},null],[{},'stop']])
      response.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
    response.end('data: [DONE]\n\n');
  },async({cwd,home,ready})=>{
    const dir=resolve(home,'projects');
    const db=new DatabaseSync(resolve(dir,readdirSync(dir)[0],'journal.db'),{readOnly:true});
    const last=db.prepare('SELECT coalesce(max(seq),0) AS n FROM events');
    const events=db.prepare("SELECT kind,payload FROM events WHERE seq>? AND kind IN ('model.usage','tool.started','context.compacted') ORDER BY seq");
    const task=page.getByLabel('Задача',{exact:true});
    const question='В приложении найди строку с меткой PINE. Верни только шестизначное число в конце этой строки без форматирования. Не вызывай инструменты.';
    try{
      for(let pair=0;pair<(live?12:2);pair++){
        const {source,row,answer,line}=sample(pair,corpus),name='trace-'+pair+'.txt';
        expect(Buffer.byteLength(source)).toBeLessThanOrEqual(8192);
        writeFileSync(resolve(cwd,name),source);
        for(const full of (pair%2?[false,true]:[true,false])){
          const seq=last.get().n;
          expected={full,answer};
          await task.fill(question);
          await page.locator('header .path').click();
          const project=page.getByRole('dialog',{name:'Проект'});
          await project.locator('.fx-list').getByRole('button',{name,exact:true}).click();
          const direct=!full && (live?!!process.env.BFG_TEST_SELECTION:pair===1);
          const find=!full&&!direct&&(live?!!process.env.BFG_TEST_FILE_FIND:pair===0);
          if(find){
            await project.getByRole('button',{name:/Найти в файле/}).click();
            const field=project.getByRole('textbox',{name:'Искать в тексте файла'});
            await field.fill('pine');
            await expect(project.locator('.fx-find mark')).toHaveText(row.trim());
            if(!pair)await page.screenshot({path:info.outputPath('selection.png')});
            await field.press('Control+Enter');
          }else if(direct){
            await project.locator('.fx-stage pre').evaluate((node,target)=>{
              const text=node.firstChild, offset=text.data.indexOf(target);
              const range=document.createRange(),selection=window.getSelection();
              range.setStart(text,offset);
              range.setEnd(text,offset+target.length);
              selection.removeAllRanges();
              selection.addRange(range);
            },row);
            await expect(project.getByRole('button',{name:/Вложить выделенное/})).toBeVisible();
            if(!pair)await page.screenshot({path:info.outputPath('selection.png')});
            await page.keyboard.press('Control+Enter');
          }else{
            await project.getByRole('button',{name:'Выбрать строки для задачи'}).click();
            const dialog=page.getByRole('dialog',{name:'Фрагмент файла'});
            if(!full)await dialog.getByRole('textbox').fill('PINE');
            expect(await dialog.locator('pre').textContent()).toBe(full?source:row);
            if(!pair&&!full)await page.screenshot({path:info.outputPath('selection.png')});
            await dialog.getByRole('button',{name:'Приложить строки'}).click();
          }
          await expect(project).toHaveCount(0);
          await expect(task).toHaveValue(question);
          expect(sends).toHaveLength(runs.length);
          await task.press('Enter');
          await expect(task).toHaveValue('');
          await expect(page.locator('.badge')).toHaveText('Готов к работе',{timeout:45000});
          await ready();
          expect(sends).toHaveLength(runs.length+1);
          expect(sends.at(-1)).toHaveLength(1);
          const [attachment]=sends.at(-1);
          expect(attachment.text).toBe(full?source:row);
          const items=events.all(seq);
          const usage=items.filter(e=>e.kind==='model.usage').map(e=>JSON.parse(e.payload).usage);
          expect(usage.length).toBeGreaterThan(0);
          await expect(page.locator('article.delta').last().locator('div').first()).not.toBeEmpty();
          const exact=(await page.locator('article.delta > div').last().innerText()).trim()===answer;
          const sum=key=>usage.reduce((s,u)=>s+u[key],0);
          const result={corpus,pair,full,direct,find,line,bytes:Buffer.byteLength(attachment.text),exact,
            source_sha256:createHash('sha256').update(source).digest('hex'),
            input:sum('input'),cached:sum('cached'),output:sum('output'),calls:usage.length,
            tools:items.filter(e=>e.kind==='tool.started').length,compactions:items.filter(e=>e.kind==='context.compacted').length};
          if(live)console.log('text pair',JSON.stringify(result));
          runs.push(result);
        }
      }
    }finally{db.close()}
  },{live,script:true});
  for(const r of runs){
    expect.soft(r.exact).toBe(true);
    expect.soft(r.tools).toBe(0);
    expect.soft(r.compactions).toBe(0);
    if(live)expect.soft(r.input).toBeGreaterThan(0);
  }
});
