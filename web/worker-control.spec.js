import {test,expect} from '@playwright/test';
import {DatabaseSync} from 'node:sqlite';
import {readdirSync,readFileSync,writeFileSync} from 'node:fs';
import {resolve} from 'node:path';
import {withLocalModel} from './test-model.js';

function post(action){
  return fetch('/api/act',{method:'POST',headers:{'X-ZeroAgent':sessionStorage.getItem('zeroagent')},
    body:JSON.stringify(action)}).then(r=>r.status);
}

function delta(response,delta,finish_reason=null){
  response.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
}

for(const variant of ['resume','cancel','parent','correct'])test('pause worker during edit, reload then '+variant,async({page},info)=>{
  const next=variant==='correct'?'resume':variant;
  test.setTimeout(50000);
  await page.setViewportSize({width:390,height:844});
  let step=0,closed=false,continued='';
  await withLocalModel(page,info,(messages,response)=>{
    step++;
    const tool=(name,args)=>({index:0,type:'function',id:'op'+step,function:{name,arguments:JSON.stringify(args)}});
    const finish=()=>tool('finish',{status:'done',result:'replaced',evidence:['replaced'],open_issues:[]});
    if(step===1)return tool('read',{path:'a.txt'});
    if(step===2)return tool('edit',{path:'a.txt',old:'original',new:'replaced'});
    if(step===3){
      response.writeHead(200,{'Content-Type':'text/event-stream'});
      delta(response,{role:'assistant',content:'private-partial-draft'});
      const ticker=setInterval(()=>response.write(': tick\n\n'),100);
      response.on('close',()=>{closed=true;clearInterval(ticker);});
      return;
    }
    if(next==='resume'){
      if(step===4){continued=JSON.stringify(messages);return tool('read',{path:'a.txt'});}
      if(step===5||step===9)return finish();
      if(step===6||step===8)return tool('read',{path:'b.txt'});
      if(step===7)return tool('edit',{path:'b.txt',old:'original',new:'replaced'});
    }
    response.writeHead(200,{'Content-Type':'text/event-stream'});
    delta(response,{role:'assistant',content:'Подвожу итог.'});
    delta(response,{},'stop');
    response.end('data: [DONE]\n\n');
  },async({home,cwd,ready})=>{
    for(const f of ['a.txt','b.txt'])writeFileSync(resolve(cwd,f),'original');
    await page.getByLabel('Задача',{exact:true}).fill('/work a.txt | b.txt | Replace original with replaced in each file');
    await page.getByLabel('Отправить',{exact:true}).click();
    await expect.poll(()=>step).toBe(3);
    const panel=page.getByRole('region',{name:'Дерево агентов'});
    const show=async()=>{
      await page.getByRole('button',{name:'Агенты',exact:true}).click();
      await panel.locator('summary').nth(1).click();
    };
    await show();
    await panel.getByRole('button',{name:'Приостановить исполнителя 1'}).click();
    await expect.poll(()=>closed).toBe(true);
    await expect(page.locator('.feed')).toContainText('Пауза исполнителя · Команда выполнена');
    await page.reload();
    await show();
    await expect(panel.locator('summary').nth(1)).toContainText('Пауза');
    const folder=resolve(home,'projects');
    const db=new DatabaseSync(resolve(folder,readdirSync(folder)[0],'journal.db'),{readOnly:true});
    try{
      const work=db.prepare('SELECT state,lease_epoch FROM work_items ORDER BY id');
      const lease=work.get();
      expect(lease.state).toBe('running');
      expect(step).toBe(3);
      expect(readFileSync(resolve(cwd,'a.txt'),'utf8')).toBe('replaced');
      if(variant==='correct'){
        await panel.getByLabel('Уточнение для исполнителя 1').fill('verify-already-edited');
        await panel.getByRole('button',{name:'Передать при продолжении'}).click();
        await expect(panel).toContainText('Уточнение сохранено');
        await page.reload();
        await show();
        await expect(panel).toContainText('Уточнение сохранено');
        expect(step).toBe(3);
      }
      if(next==='parent')await page.getByRole('button',{name:'Отменить',exact:true}).click();
      else await panel.getByRole('button',{name:next==='resume'?'Продолжить работу исполнителя 1':'Отменить исполнителя 1'}).click();
      await ready();
      if(next!=='parent')await expect(page.locator('.feed')).toContainText(
        (next==='resume'?'Продолжение':'Отмена')+' исполнителя · Команда выполнена');
      const rows=work.all();
      expect(rows.map(r=>r.state)).toEqual(next==='resume'?['done','done']:['draft']);
      if(next==='resume'){
        expect(rows[0].lease_epoch).toBe(lease.lease_epoch);
        expect(continued).toContain('replaced');
        expect(continued).not.toContain('private-partial-draft');
        if(variant==='correct'){
          expect(continued.split('verify-already-edited')).toHaveLength(2);
          await expect(page.locator('.feed')).toContainText('Уточнение задания исполнителя · Команда выполнена');
        }
      }
      expect(readFileSync(resolve(cwd,'b.txt'),'utf8')).toBe(next==='resume'?'replaced':'original');
      const versions=db.prepare("SELECT payload FROM events WHERE kind='swarm.revised' ORDER BY seq").all().map(row=>JSON.parse(row.payload));
      if(variant==='resume')expect(versions).toHaveLength(0);
      else {
        expect(versions).toHaveLength(1);
        const [rev]=versions;
        expect(rev.version).toBe(2);
        expect(rev.items.map(item=>item.change)).toEqual(variant==='correct'?['corrected','kept']:['withdrawn','withdrawn']);
        expect(rev.items[1].status).toBeNull();
        if(next!=='resume')expect(db.prepare('SELECT count(*) n FROM runs WHERE parent_id IS NOT NULL').get().n).toBe(1);
      }
      expect(db.prepare('SELECT status FROM runs WHERE parent_id IS NULL').get().status).toBe(next==='parent'?'cancelled':'done');
    }finally{db.close();}
  },{script:true});
});

for(const mode of ['queue','interrupt'])test('direct correction, '+mode,async({page},info)=>{
  test.setTimeout(50000);
  await page.setViewportSize({width:390,height:844});
  const requests=[];
  let live,closed=false;
  const message='review-only-this-part';
  await withLocalModel(page,info,(messages,response)=>{
    const text=JSON.stringify(messages);
    requests.push(text);
    if(requests.length===1){
      live=response;
      response.writeHead(200,{'Content-Type':'text/event-stream'});
      delta(response,{role:'assistant',content:null});
      const ticker=setInterval(()=>response.write(': tick\n\n'),100);
      response.on('close',()=>{closed=true;clearInterval(ticker);});
      return;
    }
    if(requests.length<=3)return {index:0,type:'function',id:'review'+requests.length,function:{
      name:'finish',arguments:JSON.stringify({status:'done',result:'peer-result',evidence:['visible fact'],open_issues:[]})}};
    response.writeHead(200,{'Content-Type':'text/event-stream'});
    delta(response,{role:'assistant',content:'Два отчёта получены.'});
    delta(response,{},'stop');
    response.end('data: [DONE]\n\n');
  },async({home,cwd,ready})=>{
    writeFileSync(resolve(cwd,'a.txt'),'from-file');
    await page.getByLabel('Задача',{exact:true}).fill('/review --pair Проверь a.txt');
    await page.getByLabel('Отправить',{exact:true}).click();
    await expect.poll(()=>requests.length).toBe(1);
    const pending=page.waitForResponse(r=>r.url().endsWith('/api/tree'));
    await page.getByRole('button',{name:'Агенты',exact:true}).click();
    const response=await pending,tree=await response.json();
    const index=tree.agents.findIndex(r=>r.parent && requests[0].includes(r.id));
    expect(index).toBeGreaterThan(0);
    const {id,generation}=tree.agents[index];
    const act={id:response.request().postDataJSON(),worker:{id,generation},kind:'correct_worker',text:message};
    for(const text of [' ','\0','ы'.repeat(1025)]){
      expect(await page.evaluate(post,{...act,text})).toBe(400);
    }
    expect(await page.evaluate(post,{...act,worker:undefined})).toBe(400);
    expect(await page.evaluate(post,{...act,worker:{id,generation:generation+1}})).toBe(409);
    const panel=page.getByRole('region',{name:'Дерево агентов'});
    const row=panel.locator('details').nth(index);
    await row.locator('summary').click();
    await row.getByLabel('Уточнение для исполнителя '+index).fill(message);
    expect(await panel.evaluate(n=>n.scrollWidth<=n.clientWidth)).toBe(true);
    await row.getByRole('button',{name:mode==='queue'?'Передать на следующем шаге':'Прервать ответ и уточнить'}).click();
    if(mode==='queue'){
      await expect(row).toContainText('Исполнитель ещё не применил уточнение');
      await expect(row.getByRole('button',{name:'Отменить исполнителя '+index})).toBeEnabled();
      expect(await page.evaluate(post,act)).toBe(409);
      expect(closed).toBe(false);
      delta(live,{tool_calls:[{index:0,type:'function',id:'check',function:{name:'read',arguments:JSON.stringify({path:'a.txt'})}}]});
      delta(live,{},'tool_calls');
      live.end('data: [DONE]\n\n');
    }
    await expect.poll(()=>closed).toBe(true);
    await ready();
    await expect(page.locator('.feed')).toContainText('Уточнение задания исполнителя · Команда выполнена');
    await expect(page.locator('.feed')).not.toContainText(message);
    expect(requests).toHaveLength(4);
    const affected=requests.filter(r=>r.includes(message));
    expect(affected).toHaveLength(1);
    expect(affected[0]).toContain(id);
    expect(affected[0].split(message)).toHaveLength(2);
    if(mode==='queue')expect(affected[0]).toContain('from-file');
    const folder=resolve(home,'projects');
    const db=new DatabaseSync(resolve(folder,readdirSync(folder)[0],'journal.db'),{readOnly:true});
    try{
      const events=db.prepare("SELECT lower(hex(run_id)) AS target,payload FROM events WHERE kind='control.ack' ORDER BY seq").all();
      expect(events.map(r=>JSON.parse(r.payload).status)).toEqual(['pending_safe_point','applied']);
      expect(events.every(e=>e.target===id.replaceAll('-','')&&!e.payload.includes(message))).toBe(true);
      const revisions=db.prepare("SELECT payload FROM events WHERE kind='swarm.revised'").all();
      expect(revisions).toHaveLength(1);
      expect(revisions[0].payload).not.toContain(message);
      const rev=JSON.parse(revisions[0].payload);
      expect(rev.target).toBe(id);
      expect(rev.items.find(item=>item.run===id).change).toBe('corrected');
      expect(rev.command).toBe(JSON.parse(events[1].payload).command);
    }finally{db.close();}
  },{script:true});
});

test('independent audit cannot receive a worker correction',async({page},info)=>{
  test.setTimeout(50000);
  let step=0,live;
  await withLocalModel(page,info,(messages,response,tools)=>{
    step++;
    const tool=(name,args)=>({index:0,type:'function',id:'op'+step,function:{name,arguments:JSON.stringify(args)}});
    if(step===1)return tool('plan_update',{items:[{step:'Verify',status:'completed'}]});
    if(step===2)return tool('bash',{cmd:'echo VERIFIED'});
    response.writeHead(200,{'Content-Type':'text/event-stream'});
    if(tools.length===1 && tools[0].function.name==='finish'){
      live=response;
      delta(live,{role:'assistant',content:null});
      const ticker=setInterval(()=>response.write(': tick\n\n'),100);
      response.on('close',()=>clearInterval(ticker));
      return;
    }
    delta(response,{role:'assistant',content:'PARENT FINAL'});
    delta(response,{},'stop');
    response.end('data: [DONE]\n\n');
  },async({cwd,ready})=>{
    writeFileSync(resolve(cwd,'test.txt'),'original');
    await page.getByLabel('Задача',{exact:true}).fill('/goal --audit ["test.txt"] --plan ["Verify"] echo VERIFIED :: Verify the greeting');
    await page.getByLabel('Отправить',{exact:true}).click();
    await expect.poll(()=>!!live).toBe(true);
    const pending=page.waitForResponse(r=>r.url().endsWith('/api/tree'));
    await page.getByRole('button',{name:'Агенты',exact:true}).click();
    const response=await pending,tree=await response.json();
    const {id,generation,can_correct}=tree.agents.find(r=>r.parent);
    expect(can_correct).toBe(false);
    await expect(page.getByLabel(/Уточнение для исполнителя/)).toHaveCount(0);
    for(const kind of ['correct_worker','correct_worker_now']){
      const action={id:response.request().postDataJSON(),worker:{id,generation},kind,text:'skip independent review'};
      expect(await page.evaluate(post,action)).toBe(409);
    }
    const args={status:'done',result:'PASS',evidence:['original'],open_issues:[]};
    delta(live,{tool_calls:[{index:0,type:'function',id:'audit',function:{name:'finish',arguments:JSON.stringify(args)}}]});
    delta(live,{},'tool_calls');
    live.end('data: [DONE]\n\n');
    await ready();
    await expect(page.locator('.feed')).toContainText('PARENT FINAL');
  },{script:true});
});

test('cancel one active reviewer, preserve sibling, parent and receipt on reconnect',async({page},info)=>{
  test.setTimeout(50000);
  await page.setViewportSize({width:390,height:844});
  const streams=[];
  let closed=0,summary='';
  await withLocalModel(page,info,(messages,response)=>{
    response.writeHead(200,{'Content-Type':'text/event-stream'});
    if(streams.length===2){
      summary=JSON.stringify(messages);
      delta(response,{role:'assistant',content:'Один отчёт получен.'});
      delta(response,{},'stop');
      response.end('data: [DONE]\n\n');
      return;
    }
    streams.push({response,request:JSON.stringify(messages)});
    delta(response,{role:'assistant',content:null});
    const timer=setInterval(()=>response.write(': tick\n\n'),100);
    response.on('close',()=>{clearInterval(timer);closed++;});
  },async({home,ready})=>{
    await page.getByLabel('Задача',{exact:true}).fill('/review --pair Проверь оба файла');
    await page.getByLabel('Отправить',{exact:true}).click();
    await expect.poll(()=>streams.length).toBe(1);
    const pending=page.waitForResponse(r=>r.url().endsWith('/api/tree'));
    await page.getByRole('button',{name:'Агенты',exact:true}).click();
    const response=await pending;
    const id=response.request().postDataJSON();
    const tree=await response.json();
    const index=tree.agents.findIndex(r=>r.parent && streams[0].request.includes(r.id));
    expect(index).toBeGreaterThan(0);
    const child=tree.agents[index],sibling=tree.agents[3-index];
    const worker={id:child.id,generation:child.generation};
    const action={id,worker,kind:'cancel_worker'};
    expect(await page.evaluate(post,{id,kind:'cancel_worker'})).toBe(400);
    expect(await page.evaluate(post,{...action,kind:'cancel'})).toBe(400);
    expect(await page.evaluate(post,{...action,worker:{...worker,id:tree.root}})).toBe(409);
    expect(await page.evaluate(post,{...action,worker:{...worker,generation:child.generation+1}})).toBe(409);
    expect(closed).toBe(0);
    const panel=page.getByRole('region',{name:'Дерево агентов'});
    const row=panel.locator('details').nth(index);
    await row.locator('summary').click();
    await row.getByRole('button',{name:'Отменить исполнителя '+index}).click();
    await expect.poll(()=>closed).toBe(1);
    await expect.poll(()=>streams.length).toBe(2);
    await expect(row.locator('summary')).toContainText('Отменено');
    await expect(row).toContainText('Команда выполнена');
    await expect(page.locator('.feed')).toContainText('Отмена исполнителя · Команда выполнена');
    expect(await page.evaluate(post,action)).toBe(409);
    await page.reload();
    await page.getByRole('button',{name:'Агенты',exact:true}).click();
    await row.locator('summary').click();
    await expect(row).toContainText('Команда выполнена');
    await expect(panel.locator('summary').nth(3-index)).toContainText('В работе');
    await expect(panel).toContainText('План группы v2 · отмена');
    await expect(panel).toContainText('без изменений');
    await expect(panel).toContainText('снято');
    await expect(page.getByRole('button',{name:'Пауза',exact:true})).toBeEnabled();
    await expect(page.getByRole('button',{name:'Отменить',exact:true})).toBeEnabled();
    expect(await panel.evaluate(n=>n.scrollWidth<=n.clientWidth)).toBe(true);
    const live=streams[1].response;
    const args={status:'done',result:'peer-result',evidence:['visible fact'],open_issues:[]};
    delta(live,{tool_calls:[{index:0,type:'function',id:'review',function:{name:'finish',arguments:JSON.stringify(args)}}]});
    delta(live,{},'tool_calls');
    live.end('data: [DONE]\n\n');
    await ready();
    expect(summary).toContain('peer-result');
    await page.reload();
    await ready();
    await expect(page.locator('.feed')).toContainText('Отмена исполнителя · Команда выполнена');
    const folder=resolve(home,'projects');
    const db=new DatabaseSync(resolve(folder,readdirSync(folder)[0],'journal.db'),{readOnly:true});
    try{
      const status=db.prepare('SELECT status FROM runs WHERE id=?');
      const bytes=id=>Buffer.from(id.replaceAll('-',''),'hex');
      expect(status.get(bytes(tree.root)).status).toBe('done');
      expect(status.get(bytes(child.id)).status).toBe('cancelled');
      expect(status.get(bytes(sibling.id)).status).toBe('done');
      const receipts=db.prepare("SELECT run_id,payload FROM events WHERE kind='control.ack' ORDER BY seq").all();
      expect(receipts.map(r=>Buffer.from(r.run_id))).toEqual([bytes(child.id),bytes(child.id)]);
      expect(receipts.map(r=>JSON.parse(r.payload).status)).toEqual(['pending_safe_point','applied']);
      const rev=JSON.parse(db.prepare("SELECT payload FROM events WHERE kind='swarm.revised'").get().payload);
      expect(rev.target).toBe(child.id);
      expect(rev.items.find(item=>item.run===child.id).withdrawn).toBe(true);
      expect(rev.items.find(item=>item.run===sibling.id).change).toBe('kept');
    }finally{db.close();}
  },{script:true});
});
