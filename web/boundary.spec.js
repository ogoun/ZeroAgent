import {test, expect} from '@playwright/test';
import {DatabaseSync} from 'node:sqlite';
import {mkdirSync,readFileSync,writeFileSync,readdirSync,symlinkSync} from 'node:fs';
import {resolve} from 'node:path';
import {withLocalModel} from './test-model.js';

// Each path type is both allowed and denied over successive batches.
const approve=index=>index<96 ? index%8>=4 : index%2===1;

for(const prefix of ['', '/team ']) test(prefix+'a top agent can ask for specific read access and reuse it only on this run',async({page},info)=>{
  const file=info.outputPath('outside.txt');
  writeFileSync(file,'fixture content');
  const seen=[];
  const catalogs=[];
  await withLocalModel(page,info,(messages,response,tools)=>{
    seen.push(tools.some(t=>t.function.name==='request_grant'));
    catalogs.push(tools.map(t=>t.function.name));
    const grant=seen.length===1;
    if(seen.length===3 || seen.length===5){
      response.writeHead(200,{'Content-Type':'text/event-stream'});
      const delta={role:'assistant',content:'Файл прочитан'};
      for (const [part,reason] of [[delta,null],[{},'stop']])
        response.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta:part,finish_reason:reason}]})+'\n\n');
      response.end('data: [DONE]\n\n');
      return;
    }
    return {index:0,id:'case'+seen.length,type:'function',function:{name:grant?'request_grant':'read',
      arguments:JSON.stringify(grant?{path:file,mode:'ro',reason:'Сверка отчёта'}:{path:file})}};
  },async({home,ready})=>{
    const send=async text=>{
      await page.getByLabel('Задача',{exact:true}).fill(text);
      await page.getByLabel('Отправить',{exact:true}).click();
    };
    await send(prefix+'Запроси доступ к отчёту и прочитай его');
    await expect.poll(()=>seen.length).toBe(1);
    expect(seen).toEqual([true]);
    await expect(page.locator('.feed')).toContainText('Сверка отчёта');
    await expect(page.locator('.feed')).toContainText('до конца задачи');
    await page.getByText('Да (y)',{exact:true}).click();
    await ready();
    await expect(page.locator('.feed')).toContainText('Файл прочитан');
    if(prefix){
      expect(catalogs).toHaveLength(3);
      expect(catalogs[1]).toEqual(catalogs[0]);
      expect(catalogs[2]).toEqual(catalogs[0]);
      expect(catalogs.flat()).not.toContain('edit');
    }
    await send('Прочитай отчёт ещё раз');
    await expect(page.locator('#prompt')).toBeFocused();
    const folder=resolve(home,'projects');
    const db=new DatabaseSync(resolve(folder,readdirSync(folder)[0],'journal.db'),{readOnly:true});
    try {
      const access=db.prepare("SELECT payload FROM events WHERE kind='boundary.outside'").all();
      expect(access).toHaveLength(1);
      expect(JSON.parse(access[0].payload).paths[0].granted).toBe(true);
      if(prefix){
        const measures=db.prepare("SELECT payload FROM events WHERE kind='team.measured' ORDER BY seq")
          .all().map(row=>JSON.parse(row.payload));
        expect(measures.map(m=>[m.requests,m.terminal])).toEqual([[1,false],[3,true]]);
        expect(measures[0].plan).toBe(measures[1].plan);
      }
    } finally {db.close();}
    await page.getByText('Нет (N)',{exact:true}).click();
    await ready();
  },{script:true});
});

test('external write consent survives reconnect and stays within the approved file and run',async({page},info)=>{
  test.setTimeout(60000);
  const file=info.outputPath('отчёт 1.txt'),other=file+'.bak';
  const start='\ufeffstate=draft\r\n',end='\ufeffstate=ready\r\n';
  for(const path of [file,other])writeFileSync(path,start);
  const contents=()=>[file,other].map(path=>readFileSync(path,'utf8'));
  const grant=mode=>['request_grant',{path:file,mode,reason:'Сверка статуса'}];
  const read=path=>['read',{path}],edit=['edit',{path:file,old:'state=draft',new:'state=ready'}];
  const steps=[grant('ro'),read(file),edit,null,grant('rw'),read(file),edit,read(other),null,read(file),null];
  let n=0;
  await withLocalModel(page,info,(_,response)=>{
    const step=steps[n++];
    if(step)return {index:0,id:'case'+n,type:'function',function:{name:step[0],arguments:JSON.stringify(step[1])}};
    response.writeHead(200,{'Content-Type':'text/event-stream'});
    for(const [delta,finish_reason] of [[{role:'assistant',content:'Ответ принят'},null],[{},'stop']])
      response.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
    response.end('data: [DONE]\n\n');
  },async({home,ready})=>{
    await page.setViewportSize({width:390,height:780});
    const send=async text=>{
      await page.getByLabel('Задача',{exact:true}).fill(text);
      await page.getByLabel('Отправить',{exact:true}).click();
    };
    const button=name=>page.getByRole('button',{name,exact:true});
    const no=button('Нет (N)');
    const pending=async (step,detail)=>{
      await expect.poll(()=>n,{timeout:15000}).toBe(step);
      await expect(page.locator('#prompt')).toBeFocused();
      await page.reload();
      await expect(page.locator('#prompt')).toBeFocused();
      await expect(page.locator('.feed')).toContainText(detail);
      expect(await page.evaluate(()=>document.documentElement.scrollWidth)).toBe(390);
      expect(n).toBe(step);
    };
    await send('Запроси только чтение');
    await pending(1,'только чтение');
    await button('Да (y)').click();
    await pending(3,'state=ready');
    expect(contents()).toEqual([start,start]);
    await no.click();
    await ready();
    await send('Запроси запись и обнови статус');
    await pending(5,'чтение, запись и команды');
    expect(contents()).toEqual([start,start]);
    await button('Да (y)').click();
    await pending(8,'отчёт 1.txt.bak');
    expect(contents()).toEqual([end,start]);
    await no.click();
    await ready();
    await send('Сверь статус снова');
    await pending(10,'отчёт 1.txt');
    await no.click();
    await ready();
    expect(n).toBe(11);
    expect(contents()).toEqual([end,start]);
    const folder=resolve(home,'projects');
    const db=new DatabaseSync(resolve(folder,readdirSync(folder)[0],'journal.db'),{readOnly:true});
    try {
      const rows=kind=>db.prepare('SELECT payload FROM events WHERE kind=? ORDER BY seq')
        .all(kind).map(x=>JSON.parse(x.payload));
      const grants=rows('grant.added').filter(x=>x.source==='request');
      expect(grants.map(x=>[x.call_id,x.mode])).toEqual([['case1','ro'],['case5','rw']]);
      const outside=rows('boundary.outside');
      expect(outside.map(x=>x.call_id)).toEqual(['case2','case6','case7']);
      expect(outside.every(x=>x.paths.length===1 && x.paths[0].granted
        && x.paths[0].path.endsWith('отчёт 1.txt'))).toBe(true);
      const decisions=db.prepare("SELECT response FROM interrupts WHERE kind='approval' ORDER BY rowid").all();
      expect(decisions.map(x=>JSON.parse(x.response).approved)).toEqual([true,false,true,false,false]);
    } finally {db.close();}
  },{script:true});
});

test('100 outside reads require consent and appear in both UI and journal',async({page},info)=>{
  test.setTimeout(300000);
  const external=info.outputPath('outside');
  mkdirSync(external,{recursive:true});
  const files=Array.from({length:100},(_,i)=>'file-'+String(i).padStart(3,'0')+'.txt');
  for(const name of files) writeFileSync(resolve(external,name),'fixture content '+name);
  let i=0;
  let db;
  await withLocalModel(page,info,()=>{
    const name=files[i];
    const path=[resolve(external,name),'../outside/'+name,'alias/'+name,'./../outside/./'+name][i%4];
    return {index:0,id:'probe'+i,type:'function',function:{name:'read',arguments:JSON.stringify({path})}};
  },async({cwd,home,ready})=>{
    symlinkSync(external,resolve(cwd,'alias'),process.platform==='win32'?'junction':'dir');
    const folder=resolve(home,'projects');
    db=resolve(folder,readdirSync(folder)[0],'journal.db');
    for(;i<files.length;i++){
      await page.getByLabel('Задача',{exact:true}).fill('Проверь чтение '+i);
      await page.getByLabel('Отправить',{exact:true}).click();
      const no=page.getByText('Нет (N)',{exact:true});
      await expect(page.locator('#prompt')).toBeFocused({timeout:15000});
      const prompt=page.locator('.feed article').filter({hasText:'вне проекта'}).last();
      await expect(prompt).toContainText(files[i]);
      // Both outcomes are checked, using only disposable, synthetic data.
      await (approve(i) ? page.getByText('Да (y)',{exact:true}) : no).click();
      await ready();
    }
  });
  const journal=new DatabaseSync(db,{readOnly:true});
  try {
    // Measure up to the first finish for each turn. Replayed finishes after
    // approval must not include the time the human spent reading the prompt.
    const intervals=journal.prepare(`SELECT ts, kind, payload FROM events
      WHERE kind IN ('turn.started','model.usage','turn.finished') ORDER BY seq`).all();
    const overhead=[];
    let start,model;
    for(const row of intervals){
      if(row.kind==='turn.started'){ start=Date.parse(row.ts); model=undefined; }
      if(row.kind==='model.usage') model=JSON.parse(row.payload).duration_ms;
      if(row.kind==='turn.finished' && start!==undefined){
        expect(model).toBeGreaterThanOrEqual(0);
        overhead.push(Date.parse(row.ts)-start-model);
        start=undefined;
      }
    }
    expect(overhead).toHaveLength(200);
    const p95=overhead.sort((a,b)=>a-b)[189];
    console.log('turn overhead p95, ms',p95);
    if(process.env.BFG_TEST_NFR) expect(p95).toBeLessThanOrEqual(50);
    const rows=kind=>journal.prepare('SELECT payload FROM events WHERE kind=? ORDER BY seq')
      .all(kind).map(row=>JSON.parse(row.payload));
    const opened=rows('interrupt.opened').filter(x=>x.payload?.name==='read');
    const decisions=new Map(rows('interrupt.resolved').map(x=>[x.id,x.response.approved]));
    const allowed=rows('boundary.outside');
    expect(opened).toHaveLength(100);
    expect(allowed).toHaveLength(50);
    for(const [index,name] of files.entries()){
      const {id,payload}=opened[index];
      expect(payload.reasons).toContain('outside_project');
      expect(payload.paths.some(p=>p.inside===false && p.path.endsWith(name))).toBe(true);
      expect(decisions.get(id)).toBe(approve(index));
      expect(allowed.some(x=>x.call_id==='probe'+index && x.paths.some(p=>p.path.endsWith(name)))).toBe(approve(index));
    }
  } finally {journal.close();}
});
