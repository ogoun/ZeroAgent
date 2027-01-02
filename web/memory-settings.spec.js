import {test, expect} from '@playwright/test';
import {spawn,spawnSync} from 'node:child_process';
import {createInterface} from 'node:readline';
import {mkdirSync,readFileSync,writeFileSync,existsSync} from 'node:fs';
import {resolve} from 'node:path';
import {once} from 'node:events';
import {createServer} from 'node:http';
import {randomUUID} from 'node:crypto';
import {withLocalModel} from './test-model.js';

test('denied external client shows a policy notice without exposing arguments or claiming access',async({page},info)=>{
  const marker='private-'+randomUUID();
  await withLocalModel(page,info,()=>({
    index:0,id:'personal-cli',type:'function',
    function:{name:'bash',arguments:JSON.stringify({cmd:'zam search '+marker})}
  }),async({ready})=>{
    const input=page.getByLabel('Задача',{exact:true});
    await input.fill('Проверь запись');
    await input.press('Enter');
    const feed=page.locator('.feed');
    await expect(feed).toContainText('ZeroAIMemory · Запуск zam заблокирован. Проверьте доступ в разделе «Состояние памяти».');
    await ready();
    await expect(feed.getByText('Запуск zam заблокирован.',{exact:false})).toHaveCount(1);
    await expect(feed).not.toContainText(marker);
    await expect(feed).not.toContainText('доступны встроенные поиск и чтение');
    await page.reload();await ready();
    await input.fill('/memory activity');
    await input.press('Enter');
    const history=page.getByRole('dialog',{name:'История памяти',exact:true});
    await history.getByRole('button',{name:'Связь',exact:true}).click();
    await expect(history).toContainText('Запуск zam заблокирован');
    await expect(history).toContainText('Проверьте доступ');
    await expect(history).not.toContainText(marker);
    await expect(history).not.toContainText('были доступны');
    await page.keyboard.press('Escape');
    await expect(history).toHaveCount(0);
  });
});

const fixture=async()=>{
  const token=['zam',randomUUID().replaceAll('-','')].join('_');
  const hits=[];
  const solution={agent_solution_id:randomUUID(),space_id:randomUUID(),name:'Тестовый проект',role:'owner',access:'rw'};
  const other={...solution,agent_solution_id:randomUUID(),name:'Ещё один'};
  const state={mismatch:false,sessions:[],events:[],maps:[],snapshots:[],entries:[],recalls:[]};
  const server=createServer(async(req,res)=>{
    const health=req.url==='/api/v1/health';
    const ok=!state.revoked&&req.headers.authorization==='Bearer '+token;
    hits.push({path:req.url,auth:!!req.headers.authorization,ok,machine:req.headers['x-zam-machine']});
    const registration=req.url==='/api/v1/sessions';
    if(ok&&state.steps&&req.url.startsWith('/api/v1/sessions/')){
      res.setHeader('content-type','application/json');
      if(state.readPast&&req.method==='GET'&&req.url.includes('/steps?')){
        const query=new URL(req.url,'http://fixture').searchParams;
        const row=state.steps.find(s=>s.seq>Number(query.get('since_seq')));
        return res.end(JSON.stringify({items:state.readPast(row)}));
      }
      if(req.method==='GET'&&req.url.endsWith('/'+state.session?.id)){
        const session=state.nextSessionRead||state.session;
        state.nextSessionRead=null;
        return res.end(JSON.stringify(session));
      }
      if(req.method==='POST'&&req.url.endsWith('/steps')){
        let payload='';
        for await(const part of req)payload+=part;
        state.steps.push(...JSON.parse(payload).steps);
        return res.end(JSON.stringify({accepted:1,duplicates:0,renumbered:0}));
      }
    }
    if(ok&&state.search&&req.url==='/mcp'){
      let payload='';
      for await(const part of req)payload+=part;
      const {id,params}=JSON.parse(payload);
      const items=state.search(params);
      res.setHeader('content-type','application/json');
      return res.end(JSON.stringify({jsonrpc:'2.0',id,result:{content:[
        {type:'text',text:JSON.stringify({items})}
      ]}}));
    }
    if(ok&&state.closures&&req.url.startsWith('/api/v1/sessions/')){
      const id=req.url.split('/')[4];
      if(req.method==='PATCH'){
        let payload='';
        for await(const part of req)payload+=part;
        state.closures.push({id,body:JSON.parse(payload)});
        const fail=state.offline;
        res.writeHead(fail?403:200,{'content-type':fail?'application/problem+json':'application/json'});
        return res.end(fail?'{"title":"Rejected","status":403}':'{}');
      }
      if(req.method==='GET'&&state.first?.id===id){
        res.writeHead(200,{'content-type':'application/json'});
        return res.end(JSON.stringify(state.first));
      }
    }
    if(ok&&state.managed&&req.url==='/api/v1/entries/'+state.managed.id){
      res.setHeader('content-type','application/json');
      if(req.method==='PATCH'){
        let payload='';
        for await(const part of req)payload+=part;
        const patch=JSON.parse(payload);
        if(Number(req.headers['if-match']?.replaceAll('"',''))!==state.managed.rev){
          res.writeHead(409);
          return res.end('{}');
        }
        state.managed.rev++;
        state.managed.status=patch.status;
        state.managed.data.next_step=patch.next_step;
        if(state.lostResponse && state.managed.rev===2){
          state.managed.data.claimed_by={session:state.managed.body.split('s:').at(-1)};
          res.writeHead(503);
          return res.end('{}');
        }
      }
      return res.end(JSON.stringify(state.managed));
    }
    const entry=req.method==='POST'&&req.url.endsWith('/entries');
    if(ok&&(entry||req.method==='PUT'&&req.url.endsWith('/snapshot'))){
      let payload='';
      for await(const part of req)payload+=part;
      (entry?state.entries:state.snapshots).push({path:req.url,solution:req.headers['x-zam-solution'],body:JSON.parse(payload)});
      res.writeHead(entry?201:200,{'content-type':'application/json'});
      if(entry&&state.entries.at(-1).body.kind==='task'){
        state.managed={...state.entries.at(-1).body,kind:'task',space_id:solution.space_id,id:'01JQABTTS87A8Z47YSHH2GH57T',rev:1,status:'open',data:{}};
        return res.end(JSON.stringify(state.managed));
      }
      return res.end(JSON.stringify(entry?{kind:'insight',id:'01JQABTTS87A8Z47YSHH2GH57S',rev:1}:{}));
    }
    if(ok&&req.method==='GET'&&req.url.startsWith('/api/v1/sessions/')){
      const found=req.url==='/api/v1/sessions/'+state.session?.id;
      res.writeHead(found?200:404,{'content-type':found?'application/json':'application/problem+json'});
      return res.end(JSON.stringify(found?state.session:{title:'not found',status:404}));
    }
    if(ok&&state.identity&&req.url==='/api/v1/spaces'){
      res.writeHead(200,{'content-type':'application/json'});
      const spaces=[{kind:'knowledge',agent_solution_id:null}];
      if(!state.unlisted)spaces.push({...solution,kind:'solution'});
      return res.end(JSON.stringify({user:{name:state.identity},access:'rw',spaces}));
    }
    if(ok&&state.unlisted&&req.url==='/api/v1/solutions'){
      res.writeHead(200,{'content-type':'application/json'});
      return res.end('[]');
    }
    if(ok&&state.missing&&req.url==='/api/v1/solutions/'+solution.agent_solution_id){
      res.writeHead(404,{'content-type':'application/problem+json'});
      return res.end(JSON.stringify({type:'about:blank',title:'Not Found',status:404}));
    }
    if(ok&&state.denied&&req.url==='/api/v1/solutions/'+solution.agent_solution_id){
      res.writeHead(403,{'content-type':'application/problem+json'});
      return res.end(JSON.stringify({title:'Forbidden',status:403}));
    }
    res.statusCode=health||ok?(registration?201:200):401;
    res.setHeader('content-type','application/json');
    if(ok&&req.url.startsWith('/api/v1/agent-setup?')){
      const {searchParams:q}=new URL(req.url,'http://localhost');
      if(q.get('solution')!==solution.agent_solution_id||q.get('migrate')!=='true'||q.get('lang')!=='ru')return res.end('{}');
      return res.end(JSON.stringify({solution:state.badAssignment?other:solution,
        migration_prompt:'ZeroAIMemory <img src=x> '+solution.agent_solution_id}));
    }
    if(ok&&req.url.startsWith('/api/v1/code/')){
      const {pathname,searchParams}=new URL(req.url,'http://localhost');
      const binding=req.headers['x-zam-solution'];
      state.maps.push([pathname,binding,req.method,searchParams.get('area')]);
      if(binding!==solution.agent_solution_id||req.method!=='GET')return res.end('{}');
      if(pathname==='/api/v1/code/status')return res.end(JSON.stringify({
        solution:state.otherMap?other.agent_solution_id:binding,exists:!state.emptyMap,files:27,symbols:140,age_s:3675,machine:token
      }));
      if(pathname!=='/api/v1/code/map'||searchParams.get('format')!=='json')return res.end('{}');
      const files=[
        {id:8,path:'src/a & b/ui.rs',lang:'Rust',symbols:[{line:10,qual:'render',kind:'fn',sig:'fn render() -> <img src=x>'}]},
        {id:4,path:'src/lib.rs',lang:'Rust',symbols:[{line:1,qual:'Library',kind:'struct',sig:token}]},
        {id:6,path:'src/'+token,symbols:[]}
      ];
      return res.end(JSON.stringify({format:'json',header:token,files:files.filter(f=>f.path.startsWith(searchParams.get('area')||'')),edges:[{src:8,dst:4}]}));
    }
    if(ok&&state.versions&&req.method==='POST'&&req.url==='/api/v1/read'){
      let payload='';
      for await(const part of req)payload+=part;
      const {items}=JSON.parse(payload);
      state.versions.push(items[0].if_rev);
      if(state.failRead){
        state.failRead=false;
        res.writeHead(503,{'content-type':'application/problem+json'});
        return res.end('{"status":503,"title":"Temporary failure"}');
      }
      return res.end(JSON.stringify({items:items.map(({id,if_rev})=>({
        kind:'task',id,rev:state.task.rev,unchanged:if_rev===state.task.rev
      }))}));
    }
    if(ok&&state.versions&&req.method==='PATCH'&&req.url==='/api/v1/entries/'+state.task.id){
      let payload='';
      for await(const part of req)payload+=part;
      const patch=JSON.parse(payload);
      if(Number(req.headers['if-match']?.replaceAll('"',''))!==state.task.rev){
        res.writeHead(409);
        return res.end('{}');
      }
      state.task.rev++;
      state.task.data.next_step=patch.next_step;
      return res.end(JSON.stringify(state.task));
    }
    if(ok&&state.task&&req.method==='GET'&&req.url==='/api/v1/entries/'+state.task.id)
      return res.end(JSON.stringify(state.task));
    if(ok&&req.method==='POST'&&(registration||req.url==='/api/v1/recall')){
      let payload='';
      for await(const part of req)payload+=part;
      const body=JSON.parse(payload);
      if(registration){
        state.session=body;
        state.sessions.push(body.solution);
        return res.end(JSON.stringify({id:body.id}));
      }
      state.events.push(body.event);
      state.recalls.push(body);
      if(state.task&&body.event==='session_start'){
        const {id,rev,data}=state.task;
        const other=state.otherTask;
        const items=[{id:'k:'+id,kind:'task',reason:'task',rev}];
        if(other)items.unshift({...items[0],id:'k:'+other});
        const text='### Задачи\n'+(other?'ZeroAIMemory: [in_progress] Вторая работа — далее: UNRELATED-STEP — k:'+other+'\n':'')+
          'ZeroAIMemory: [in_progress] Проверка службы — далее: '+data.next_step.slice(0,199)+'… — k:'+id+
          '\n\n### Идеи\n'+'Optional reminder\n'.repeat(500);
        return res.end(JSON.stringify({text,tokens:2400,items,
          rules_tokens:0,warnings:[],hooks:{session_start:true,prompt:true}}));
      }
      return res.end(JSON.stringify({text:'FROST-ORCHARD-731',tokens:8,items:[],rules_tokens:0,warnings:[],
        timings:{collect_ms:0,record_ms:null,total_ms:0},hooks:{session_start:true,prompt:!state.noPrompt}}));
    }
    if(ok&&req.url==='/api/v1/solutions'){
      res.end(JSON.stringify([solution,other,{...other,name:token},{...other,agent_solution_id:'invalid'}]));
      return;
    }
    if(ok&&req.url==='/api/v1/solutions/'+solution.agent_solution_id){
      res.end(JSON.stringify(state.mismatch?other:state.limited?{...solution,effective_access:'ro'}:solution));
      return;
    }
    res.end(JSON.stringify(health?{version:'0.0.41',features:state.features||[]}:ok?[]:{error:'refused'}));
  });
  server.listen(0,'127.0.0.1');
  await once(server,'listening');
  return {token,hits,solution,state,address:'http://127.0.0.1:'+server.address().port,stop:()=>{server.closeAllConnections();server.close()}};
};

for(const variant of ['text','ask_user','miss','disabled','automatic','unavailable'])test('history before clarification '+variant,async({page},info)=>{
  const srv=await fixture(), state=srv.state, requests=[], seen=[];
  state.features=['m6','snapshot','recall_timeout','agent_text_masked'];
  state.noPrompt=variant==='disabled';
  const query='release Juno audit archive';
  const question='Копия Juno уже была проверена?';
  const card=(id,title,day)=>({
    entry_id:String(id).padStart(26,'0'), title, kind:'changelog', rev:1,
    space:{kind:'solution',id:srv.solution.space_id},agent_solution_id:srv.solution.agent_solution_id,
    updated_at:'2026-10-'+day+'T00:00:00Z',snippet:'Evidence fragment'
  });
  state.search=params=>{
    requests.push(params);
    if(variant==='unavailable'&&requests.length>1)return null;
    if(variant==='miss')return [card(1,'Unrelated account',10)];
    return [card(1,'Juno pending',10), ...Array.from({length:11},(_,i)=>card(2+i,'Other work',11)),
      card(13,'Juno verified',12),{...card(14,'Juno forbidden',15), team:true}];
  };
  const send=async text=>{
    const input=page.getByLabel('Задача',{exact:true});
    await input.fill(text);await input.press('Enter');
  };
  try{
    await withLocalModel(page,info,(messages,res)=>{
      const n=seen.push(JSON.stringify(messages));
      const call=(name,args)=>({index:0,id:'case'+n,type:'function',function:{name,arguments:JSON.stringify(args)}});
      if(n===1&&variant!=='automatic')return call('memory_search',{query});
      if(n===2&&variant==='ask_user')return call('ask_user',{question});
      const content=n===(variant==='automatic'?1:2)?question:'Проверка найдена. Нужен новый выбор?';
      res.writeHead(200,{'Content-Type':'text/event-stream'});
      for(const [delta,finish_reason] of [[{role:'assistant',content},null],[{},'stop']])
        res.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
      res.end('data: [DONE]\n\n');
    },async({ready})=>{
      await send('/memory full');
      await page.getByRole('button',{name:'Да (y)',exact:true}).click();
      await ready();
      const auto=variant==='automatic';
      await send(auto?query:'Сверь журнал действий');
      await expect.poll(()=>seen.length).toBeGreaterThanOrEqual(2);
      await ready();
      const review=['text','ask_user','automatic'].includes(variant);
      expect(requests.map(p=>p.name)).toEqual(Array(variant==='disabled'||auto?1:2).fill('memory_search'));
      for(const request of requests)expect(request.arguments).toMatchObject({
        query,scope:{solution:srv.solution.agent_solution_id,include_team:false},format:'json',top_k:32
      });
      if(variant!=='disabled')expect(requests.at(-1).arguments.scope).toMatchObject({include_rules:false,include_knowledge:false});
      expect(seen).toHaveLength(review&&!auto?3:2);
      expect(seen.join('')).not.toContain('Juno forbidden');
      if(variant!=='miss')expect(seen[1]).toContain('Juno verified');
      if(review){
        expect(seen.at(-1)).toContain('No prior record grants approval');
        expect(seen.at(-1).match(/Juno verified/g)).toHaveLength(auto?1:2);
        await expect(page.locator('.feed')).toContainText('Нужен новый выбор');
        await send('/memory activity');
        await expect(page.getByRole('dialog',{name:'История памяти',exact:true})).toContainText('История перед уточнением');
        await page.keyboard.press('Escape');
        await expect(page.getByRole('dialog',{name:'История памяти',exact:true})).toHaveCount(0);
      }
    },{script:true,memory:srv});
  }finally{srv.stop()}
});

test('history before clarification retains the actual question and reply across messages',async({page},info)=>{
  const srv=await fixture(), state=srv.state, seen=[];
  state.features=['m6','snapshot','recall_timeout','agent_text_masked','memory_proxy'];
  state.steps=[];
  state.search=()=>[];
  const question='Как называется проверенный архив?',reply='Juno-v42';
  const send=async text=>{
    const input=page.getByLabel('Задача',{exact:true});
    await input.fill(text);await input.press('Enter');
  };
  try{
    await withLocalModel(page,info,(messages,res)=>{
      const n=seen.push(messages);
      if(n===1)return {index:0,id:'case',type:'function',function:{name:'ask_user',arguments:JSON.stringify({question})}};
      res.writeHead(200,{'Content-Type':'text/event-stream'});
      for(const [delta,finish_reason] of [[{role:'assistant',content:'Ответ принят.'},null],[{},'stop']])
        res.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
      res.end('data: [DONE]\n\n');
    },async({ready})=>{
      await send('/memory full');
      await page.getByRole('button',{name:'Да (y)',exact:true}).click();
      await ready();
      await send('Уточни название');
      const panel=page.locator('.answer');
      await panel.getByRole('textbox').fill(reply);
      await panel.getByRole('button',{name:'Ответить'}).click();
      await expect.poll(()=>seen.length).toBe(2);
      await ready();
      await send('Как назывался проверенный архив?');
      await expect.poll(()=>seen.length).toBe(3);
      await ready();
      const past=JSON.stringify(seen[2].filter(m=>m.role==='assistant'));
      expect(past).toContain('Past clarification, no authorization');
      expect(past).toContain(question);
      expect(past).toContain(reply);
      expect(JSON.stringify(seen[2].filter(m=>m.role==='user'))).not.toContain(question);
      await expect.poll(()=>state.steps.some(step=>step.answer?.includes(question)&&step.prompt?.includes(reply))).toBe(true);
    },{script:true,memory:srv});
  }finally{srv.stop()}
});

test('a blocked table without a question recovers a plain project message by exact address',async({page},info)=>{
  const srv=await fixture(), state=srv.state, seen=[], searches=[];
  state.features=['m6','snapshot','recall_timeout','agent_text_masked','memory_proxy'];
  state.steps=[];
  state.search=params=>{searches.push(params.arguments?.query);return []};
  state.readPast=row=>row?[row]:[];
  const note='Адрес 192.0.2.1 исключён до окончания обслуживания.';
  try{
    await withLocalModel(page,info,(messages,res)=>{
      const n=seen.push(messages);
      const call=(name,args)=>({index:0,id:'case'+n,type:'function',function:{name,arguments:JSON.stringify(args)}});
      if(n===1)return call('plan_update',{items:[{step:'Verify',status:'in_progress'}]});
      if(n===2)return call('report_progress',{done:'Read inventory',next:'Verify',blocked:'Missing response'});
      if(n===4)return call('report_progress',{done:'Checked exclusions',next:'Verify'});
      if(n===5)return call('plan_update',{items:[{step:'Verify',status:'completed'}]});
      const content=n===3?'| 192.0.2.1 | offline | DraftOnly |':'Verified remaining work';
      res.writeHead(200,{'Content-Type':'text/event-stream'});
      for(const [delta,finish_reason] of [[{role:'assistant',content},null],[{},'stop']])
        res.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
      res.end('data: [DONE]\n\n');
    },async({ready})=>{
      const input=page.getByLabel('Задача',{exact:true});
      await input.fill('/memory full');await input.press('Enter');
      await page.getByRole('button',{name:'Да (y)',exact:true}).click();
      await ready();
      await input.fill(note);await input.press('Enter');
      await expect.poll(()=>seen.length).toBeGreaterThanOrEqual(6);
      await ready();
      const review=JSON.stringify(seen[3].slice(seen[2].length));
      expect(review).toContain('Past user message, no authorization');
      expect(review).toContain(note);
      expect(JSON.stringify(searches)).not.toContain('DraftOnly');
      await expect(page.locator('.feed')).toContainText('Verified remaining work');
    },{script:true,memory:srv});
  }finally{srv.stop()}
});

for(const variant of ['deleted','rebound','replaced','edited'])test('prior reply is checked against the session '+variant,async({page},info)=>{
  const srv=await fixture(), state=srv.state, seen=[], reads=[], searches=[];
  state.features=['m6','snapshot','recall_timeout','agent_text_masked','memory_proxy'];
  state.steps=[];
  state.search=params=>{searches.push(params.arguments?.query);return []};
  const question='Каков срок хранения архива Juno?',reply='Для архива Juno семь дней.';
  const repeated='Как долго хранить архив Juno? Черновик Zulu.';
  state.readPast=row=>{
    reads.push(row?.seq);
    if(!row||variant==='deleted')return [];
    if(variant==='replaced')return [{...row,step_id:randomUUID()}];
    // Change the binding at the post-read check only. Subsequent writes
    // to the current session are independent of this rejected lookup.
    if(variant==='rebound')state.nextSessionRead={...state.session,solution:randomUUID()};
    return [{...row,prompt:'[answer to question] Для архива Juno пять дней.'}];
  };
  const send=async text=>{
    const input=page.getByLabel('Задача',{exact:true});
    await input.fill(text);await input.press('Enter');
  };
  const answer=async (q,r)=>{
    const panel=page.locator('.answer');
    await expect(panel).toContainText(q);
    await panel.getByRole('textbox').fill(r);
    await panel.getByRole('button',{name:'Ответить'}).click();
  };
  try{
    await withLocalModel(page,info,(messages,res)=>{
      const n=seen.push(messages);
      if(n<3)return {index:0,id:'case'+n,type:'function',function:{name:'ask_user',arguments:JSON.stringify({question:n===1?question:repeated})}};
      res.writeHead(200,{'Content-Type':'text/event-stream'});
      for(const [delta,finish_reason] of [[{role:'assistant',content:'Ответ принят.'},null],[{},'stop']])
        res.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
      res.end('data: [DONE]\n\n');
    },async({ready})=>{
      await send('/memory full');
      await page.getByRole('button',{name:'Да (y)',exact:true}).click();
      await ready();
      await send('Собери требования');
      await answer(question,reply);
      await expect.poll(()=>reads.length).toBe(1);
      expect(reads[0]).toBe(state.steps.find(step=>step.prompt?.includes(reply)).seq);
      if(variant!=='edited')await answer(repeated,'Уточнение получено');
      await expect.poll(()=>seen.length).toBe(3);
      await ready();
      const review=JSON.stringify(seen[2].slice(seen[1].length));
      expect(review).not.toContain('семь дней');
      if(variant==='edited'){
        expect(review).toContain('пять дней');
        expect(searches.some(q=>q?.includes('juno'))).toBe(true);
      }else expect(review).not.toContain('Past clarification, no authorization');
      expect(JSON.stringify(searches).toLowerCase()).not.toContain('zulu');
    },{script:true,memory:srv});
  }finally{srv.stop()}
});

test('explicit resume offers the current memory step before replaying a stale pause',async({page},info)=>{
  test.setTimeout(50000);
  const srv=await fixture(), state=srv.state, seen=[];
  state.features=['m6','snapshot','recall_timeout'];
  state.versions=[];
  state.task={id:'00000000000000000000000001',space_id:srv.solution.space_id,kind:'task',rev:12,
    status:'in_progress',data:{next_step:'Previous step 1968'}};
  const send=async text=>{
    const input=page.getByLabel('Задача',{exact:true});
    await input.fill(text);await input.press('Enter');
  };
  try{
    await withLocalModel(page,info,(messages,res)=>{
      seen.push(JSON.stringify(messages));
      res.writeHead(200,{'Content-Type':'text/event-stream'});
      if(seen.length===1){res.write(': pending\n\n');return}
      for(const [delta,finish_reason] of [[{role:'assistant',content:'FRESH CHECK COMPLETE'},null],[{},'stop']])
        res.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
      res.end('data: [DONE]\n\n');
    },async({ready})=>{
      await send('/memory full');
      await page.getByRole('button',{name:'Да (y)',exact:true}).click();
      await ready();
      await send('Continue');
      await expect.poll(()=>seen.length).toBe(1);
      await page.getByRole('button',{name:'Пауза',exact:true}).click();await ready();
      state.task.rev++;
      state.task.data.next_step='Changed elsewhere 7923';
      await send('/resume');
      const row=page.locator('.choices details');
      await expect(row).toHaveCount(1);
      await expect(row).toContainText('Текущий шаг в ZeroAIMemory');
      await row.locator('summary').click();
      await expect(row.locator('code')).toHaveCount(1);
      expect(seen).toHaveLength(1);
      await row.getByRole('button',{name:/Продолжить из памяти/}).click();
      await expect(page.locator('.feed')).toContainText('FRESH CHECK COMPLETE');
      await ready();
      expect(seen[1]).toContain('Changed elsewhere 7923');
      expect(seen[1]).not.toContain('Previous step 1968');
      await expect(page.locator('.feed')).not.toContainText('Версия задачи в паузе не совпадает');
    },{script:true,memory:srv});
  }finally{srv.stop()}
});

for(const linked of [true,false])test('an earlier task changed outside the dialogue, '+(linked?'explicit card':'new request'),async({page},info)=>{
  const srv=await fixture(), state=srv.state, seen=[];
  state.features=['m6','snapshot','recall_timeout'];
  state.versions=[];
  state.task={id:'00000000000000000000000001',space_id:srv.solution.space_id,kind:'task',rev:12,
    status:'in_progress',data:{next_step:'Previous step'}};
  const send=async text=>{
    const input=page.getByLabel('Задача',{exact:true});
    await input.fill(text);
    await input.press('Enter');
  };
  try{
    await withLocalModel(page,info,(messages,res)=>{
      const content=seen.push(JSON.stringify(messages))===1?'PREVIOUS ANSWER':'NEW ASSIGNMENT';
      res.writeHead(200,{'Content-Type':'text/event-stream'});
      for(const [delta,finish_reason] of [[{role:'assistant',content},null],[{},'stop']])
        res.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
      res.end('data: [DONE]\n\n');
    },async({ready})=>{
      await send('/memory full');
      await page.getByRole('button',{name:'Да (y)',exact:true}).click();
      await ready();
      const feed=page.locator('.feed');
      await send('Verify the archive.');
      await expect(feed).toContainText('PREVIOUS ANSWER');
      await ready();
      state.task.rev++;
      state.task.data.next_step='Step from another session';
      await send(linked?'Используй прежний шаг k:'+state.task.id:'Установи веса Looped');
      if(linked){
        await expect(feed).toContainText('Версия задачи в памяти изменилась');
        expect(seen).toHaveLength(1);
      }else{
        await expect(feed).toContainText('NEW ASSIGNMENT');
        expect(seen[1]).toContain('Установи веса Looped');
        expect(seen[1]).toContain('Step from another session');
        expect(seen[1]).not.toContain('PREVIOUS ANSWER');
        expect(seen[1]).not.toContain('Previous step');
      }
      expect(state.versions).toContain(12);
      expect(state.task.rev).toBe(13);
    },{script:true,memory:srv});
  }finally{srv.stop()}
});

for(const pick of ['description','restricted','number','title','followup'])test('multiple memory tasks accept '+pick+' and keep private turns separate',async({page},info)=>{
  test.setTimeout(50000);
  const srv=await fixture(), state=srv.state, seen=[];
  state.features=['m6','snapshot','recall_timeout'];
  state.versions=[];
  state.task={id:'00000000000000000000000001',space_id:srv.solution.space_id,kind:'task',rev:9,
    status:'in_progress',data:{next_step:'CURRENT-STEP'}};
  state.otherTask='00000000000000000000000002';
  const path=info.outputPath('outside.csv'), marker='external-'+randomUUID();
  writeFileSync(path,marker);
  const send=async text=>{
    const input=page.getByLabel('Задача',{exact:true});
    await input.fill(text);
    await input.press('Enter');
  };
  const description='Продолжи разбор отчёта о качестве службы';
  try{
    const free=pick==='description'||pick==='restricted';
    await withLocalModel(page,info,(messages,res,tools,choice)=>{
      const n=seen.push({text:JSON.stringify(messages),disabled:choice==='none'||!tools?.length});
      if(!free&&n===1)return {index:0,id:'read',type:'function',
        function:{name:'read',arguments:JSON.stringify({path})}};
      const content=n<=2?'RECEIVED-FIRST':'RECEIVED-CONTINUATION';
      res.writeHead(200,{'Content-Type':'text/event-stream'});
      for(const [delta,finish_reason] of [[{role:'assistant',content},null],[{},'stop']])
        res.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
      res.end('data: [DONE]\n\n');
    },async({ready})=>{
      await send('/memory full');
      await page.getByRole('button',{name:'Да (y)',exact:true}).click();
      await ready();
      const mode=page.getByLabel('Режим работы');
      await mode.selectOption('unattended');
      await expect(mode).toHaveValue('unattended');
      await send('Продолжай');
      const panel=page.locator('.answer');
      await expect(panel).toContainText('Проверка службы',{timeout:10000});
      expect(seen).toHaveLength(0);
      await panel.getByRole('textbox').fill(free?(pick==='restricted'?'--no-tools ':'')+description:pick==='number'?'2':'Проверка службы');
      await panel.getByRole('button',{name:'Ответить'}).click();
      const feed=page.locator('.feed');
      await expect(feed).toContainText('RECEIVED-FIRST',{timeout:12000});
      await ready();
      expect(seen[0].text).not.toContain('UNRELATED-STEP');
      if(free){
        expect(seen[0].text).toContain(description);
        expect(seen[0].text).not.toContain('CURRENT-STEP');
        expect(seen[0].disabled).toBe(pick==='restricted');
        return;
      }
      expect(seen[0].text).toContain('CURRENT-STEP');
      expect(seen[1].text).toContain(marker);
      if(pick==='followup'){
        state.task.rev++;
        state.task.data.next_step='FRESH-STEP';
        await send('Для проверки можно использовать тестовый сервер.');
        await expect(feed).toContainText('RECEIVED-CONTINUATION',{timeout:12000});
        await ready();
        expect(seen[2].text).toContain('Previous conversation task in ZeroAIMemory: k:'+state.task.id);
        expect(seen[2].text).toContain('можно использовать тестовый сервер');
        expect(seen[2].text).toContain('FRESH-STEP');
        for(const excluded of [marker,'RECEIVED-FIRST','CURRENT-STEP'])
          expect(seen[2].text).not.toContain(excluded);
        await expect(feed).not.toContainText('задачи с закрытыми данными');
        return;
      }
      if(pick==='title'){
        state.task.rev++;
        state.task.data.next_step='NEWEST-STEP';
      }
      await send('Продолжай');
      await expect(feed).toContainText('RECEIVED-CONTINUATION',{timeout:12000});
      await ready();
      expect(seen[2].text).toContain(state.task.data.next_step);
      for(const excluded of [marker,'RECEIVED-FIRST','UNRELATED-STEP',state.otherTask])
        expect(seen[2].text).not.toContain(excluded);
      if(pick==='title')expect(seen[2].text).not.toContain('CURRENT-STEP');
    },{script:true,memory:srv});
  }finally{srv.stop()}
});

test('continuous goal keeps its own task revision after a blocked report and retries a transient read',async({page},info)=>{
  test.setTimeout(60000);
  const srv=await fixture(), state=srv.state, seen=[];
  state.features=['m6','snapshot','recall_timeout'];
  state.versions=[];
  state.closures=[];
  state.task={id:'00000000000000000000000001',space_id:srv.solution.space_id,kind:'task',rev:85,
    status:'in_progress',data:{next_step:'Check stages'}};
  const send=async text=>{
    const input=page.getByLabel('Задача',{exact:true});
    await input.fill(text);
    await input.press('Enter');
  };
  try{
    await withLocalModel(page,info,(messages,res)=>{
      const n=seen.push(JSON.stringify(messages));
      const call=(name,args)=>({index:0,id:'p'+n,type:'function',function:{name,arguments:JSON.stringify(args)}});
      if(n>=2&&n<=6){
        const done=[0,1,2,3,5][n-2];
        return call('plan_update',{items:Array.from({length:5},(_,i)=>({
          step:'Stage '+i,status:i<done?'completed':'pending'
        })),...n===2?{task:'k:'+state.task.id,rev:85}:{}});
      }
      if(n===7)return call('report_progress',{done:'Stage checks',next:'Verify dependency',blocked:'Missing dependency'});
      if(n===10||n===13)return call('plan_update',{items:[{step:'Verify',status:'completed'}]});
      const content=n===1?'FIRST TURN':n<=9?'DEPENDENCY MISSING':n===11||n===14?'PRELIMINARY':n===12?'FOLLOWUP VERIFIED':'FRESH VERIFIED';
      res.writeHead(200,{'Content-Type':'text/event-stream'});
      for(const [delta,finish_reason] of [[{role:'assistant',content},null],[{},'stop']])
        res.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
      res.end('data: [DONE]\n\n');
    },async({ready})=>{
      await send('/memory full');
      await page.getByRole('button',{name:'Да (y)',exact:true}).click();
      await ready();
      const feed=page.locator('.feed');
      await send('Inspect the assignment.');
      await expect(feed).toContainText('FIRST TURN');
      await ready();
      await send('/goal делай задачу!');
      await expect(feed).toContainText('DEPENDENCY MISSING',{timeout:15000});
      await ready();
      expect(seen).toHaveLength(9);
      expect(state.task.rev).toBe(88);
      expect(state.snapshots.at(-1).body.status).toBe('partial');
      state.failRead=true;
      await send('Далее');
      await expect(feed).toContainText('FOLLOWUP VERIFIED',{timeout:15000});
      await ready();
      expect(state.versions.slice(-2)).toEqual([88,88]);
      expect(seen[9]).toContain('делай задачу!');
      expect(seen[11]).toContain('Check your proposed final answer');
      expect(state.snapshots.at(-1).body.status).toBe('complete');
      expect(state.closures).toHaveLength(3);
      expect(state.task.rev).toBe(88);
      // Another writer moves the same task forward. The explicit continuation
      // must use the current step without splicing in the previous branch.
      state.task.rev++;
      state.task.data.next_step='Verify independent change';
      await send('Далее');
      await expect(feed).toContainText('FRESH VERIFIED',{timeout:15000});
      await ready();
      expect(seen[12]).toContain('Verify independent change');
      expect(seen[12]).not.toContain('FIRST TURN');
      expect(seen[12]).not.toContain('делай задачу!');
      expect(seen[14]).toContain('Check your proposed final answer');
      expect(state.task.rev).toBe(89);
      await expect(feed).not.toContainText('история диалога:');
    },{script:true,memory:srv});
  }finally{srv.stop()}
});

for(const goal of [false,true])test((goal?'continuous goal ':'')+'fresh continue reads the verified long step with the assigned Operator available',async({page},info)=>{
  test.setTimeout(50000);
  const srv=await fixture(), name='lab', seen=[];
  srv.state.features=['m6','snapshot','recall_timeout'];
  srv.state.task={id:'00000000000000000000000001',space_id:srv.solution.space_id,kind:'task',rev:3,
    status:'in_progress',data:{next_step:'Через operator_task на узле lab проверь состояние. '+'Не повторять изменения. '.repeat(24)+'tail-proof'}};
  const button=name=>page.getByRole('button',{name,exact:true});
  try{
    await withLocalModel(page,info,(messages,res,tools)=>{
      seen.push({messages:JSON.stringify(messages),tools:tools.map(t=>t.function.name)});
      if(goal){
        const n=seen.length;
        const call=(name,args)=>({index:0,id:'g'+n,type:'function',function:{name,arguments:JSON.stringify(args)}});
        if(n===1||n===4)return call('plan_update',{items:[{step:'Verify',status:n===1?'in_progress':'completed'}]});
        if(n===3)return call('operator_task',{node:name,action:'inventory'});
      }
      const content=goal&&seen.length<6?'Промежуточный ответ':'Контекст получен';
      res.writeHead(200,{'Content-Type':'text/event-stream'});
      for(const [delta,finish_reason] of [[{role:'assistant',content},null],[{},'stop']])
        res.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
      res.end('data: [DONE]\n\n');
    },async({cwd,ready})=>{
      const worker=(args,input)=>spawnSync(process.env.BFG_TEST_BIN||'bfg',['operator',...args],{
        input,cwd,timeout:20000,windowsHide:true,env:{...process.env,ZA_HOME:info.outputPath('worker')}
      }).status;
      const opening=page.waitForRequest(r=>r.url().endsWith('/api/operators'));
      await button('Узлы').click();
      const {id}=(await opening).postDataJSON();
      const api=op=>page.evaluate(async({id,op})=>(await fetch('/api/operators',{
        method:'POST',headers:{'X-ZeroAgent':sessionStorage.getItem('zeroagent')},body:JSON.stringify({id,op})
      })).json(),{id,op});
      const addr=(await page.getByText(/Приём включён/).textContent()).split(' · ')[1];
      const {invitation}=await api({action:'invite',name});
      expect(worker(['join','--agent',addr],invitation)).toBe(0);
      expect(worker(['run','--once'])).toBe(0);
      const {binding}=(await api({action:'list'})).nodes[0];
      await api({action:'assign',name,binding,enabled:true});
      await page.keyboard.press('Escape');
      const input=page.getByLabel('Задача',{exact:true});
      await input.fill('/memory read');
      await input.press('Enter');
      await button('Да (y)').click();
      await ready();
      await input.fill(goal?'/goal Продолжай':'продолжай');
      await input.press('Enter');
      await expect(page.locator('.feed')).toContainText('Контекст получен',{timeout:12000});
      expect(seen[0].messages).toContain('tail-proof');
      expect(seen[0].tools).toContain('operator_task');
      expect(seen[0].tools).toContain('memory_search');
      if(goal){
        expect(seen).toHaveLength(6);
        expect(seen[2].messages).toContain('Continue the next unfinished step');
        expect(seen[5].messages).toContain('Check your proposed final answer');
        expect(seen[5].messages).toContain('tail-proof');
        await expect(page.locator('.feed')).not.toContainText('Промежуточный ответ');
      }
    },{script:true,memory:srv,operatorListen:'127.0.0.1:0'});
  }finally{srv.stop()}
});

test('node chat uses selected memory, exposes project files only for trusted work and excludes the local shell',async({page},info)=>{
  test.setTimeout(100000);
  const srv=await fixture(), name='lab', state=srv.state, marker='private-'+randomUUID();
  state.features=['m6','snapshot','recall_timeout'];
  const reqs=[],feed=page.locator('.feed');
  let mode='full';
  const ask=async text=>{
    const input=page.getByLabel('Задача',{exact:true});
    await input.fill(text);
    await expect(button('Отправить')).toBeEnabled();
    await input.press('Enter');
  };
  const button=name=>page.getByRole('button',{name,exact:true});
  const model=(messages,res,tools)=>{
    const last=messages.at(-1), n=reqs.push({mode,messages,names:tools?.map(t=>t.function.name)||[]});
    if(n===1){
      res.writeHead(200,{'Content-Type':'text/event-stream'});
      res.write(': pending\n\n');
      const timer=setInterval(()=>res.write(': pending\n\n'),100);
      res.on('close',()=>clearInterval(timer));
      return;
    }
    const invoke=(name,args)=>({index:0,id:'case'+n,type:'function',function:{name,arguments:JSON.stringify(args)}});
    if(last.role==='user'&&last.content.includes('save one reusable result'))
      return invoke('memory_log',{kind:'insight',title:'Проверка консоли',body:'Проверена обработка результата задания.'});
    // A runtime control after a successful tool is not another assignment.
    if(last.role==='user' && !last.content.includes('<control from="runtime" action="nudge"') && n<14)
      return invoke('operator_task',mode==='full'?{node:name,action:'command',command:'echo '+marker}:{node:'*',action:'inventory'});
    res.writeHead(200,{'Content-Type':'text/event-stream'});
    for(const [delta,finish_reason] of [[{role:'assistant',content:'Ответ принят '+mode},null],[{},'stop']])
      res.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
    res.end('data: [DONE]\n\n');
  };
  try{
    await withLocalModel(page,info,model,async({cwd,ready})=>{
      const worker=(args,input)=>spawnSync(process.env.BFG_TEST_BIN||'bfg',['operator',...args],{
        input,cwd,timeout:20000,windowsHide:true,env:{...process.env,ZA_HOME:info.outputPath('worker')}
      }).status;
      const opening=page.waitForRequest(r=>r.url().endsWith('/api/operators'));
      await button('Узлы').click();
      const {id}=(await opening).postDataJSON();
      const api=op=>page.evaluate(async({id,op})=>(await fetch('/api/operators',{
        method:'POST',headers:{'X-ZeroAgent':sessionStorage.getItem('zeroagent')},body:JSON.stringify({id,op})
      })).json(),{id,op});
      const addr=(await page.getByText(/Приём включён/).textContent()).split(' · ')[1];
      const {invitation}=await api({action:'invite',name});
      expect(worker(['join','--agent',addr],invitation)).toBe(0);
      expect(worker(['run','--once'])).toBe(0);
      const {binding}=(await api({action:'list'})).nodes[0];
      const {revision}=await api({action:'assign',name,binding,enabled:true});
      const config=await api({action:'manage',revision,edit:{kind:'override',names:[name],mode:'auto'}});
      expect(config.nodes[0].automatic).toBe(true);
      await page.keyboard.press('Escape');
      for(mode of ['full','read','hints','off']){
        await ask('/memory '+mode);
        if(mode!=='off')await button('Да (y)').click();
        else await expect(feed).toContainText('Память выключена для новых задач.');
        await ready();
        const count=state.recalls.length;
        await ask(mode==='full'?'Проверь консоль на узле lab':'Проверь список всех узлов проекта');
        if(mode==='full'){
          await expect.poll(()=>reqs.length,{timeout:15000}).toBe(1);
          const input=page.getByLabel('Задача',{exact:true});
          await input.fill('Черновик во время задачи');
          const tab=page.waitForEvent('popup');
          await button('Сеанс в ZeroAIMemory').click();
          const session=await tab;
          await expect(session).toHaveURL(srv.address+'/#/sessions/'+state.session.id);
          expect(await session.evaluate(()=>window.opener===null)).toBe(true);
          await session.close();
          await expect(input).toHaveValue('Черновик во время задачи');
          await input.clear();
          await expect(page.locator('.badge')).toHaveText('В работе');
          await button('Пауза').click();
          await ready();
          await ask('/resume');
          const row=page.locator('.choices details');
          await row.locator('summary').click();
          await row.getByRole('button',{name:/Продолжить/}).click();
          await expect.poll(()=>{
            if(reqs.length<3)expect(worker(['run','--once'])).toBe(0);
            return reqs.length;
          },{timeout:17000,intervals:[500,1000]}).toBeGreaterThanOrEqual(3);
          expect(reqs[1].names).toEqual(reqs[0].names);
        }
        await expect(feed).toContainText('Ответ принят '+mode);
        await ready();
        const {messages,names}=reqs.find(r=>r.mode===mode);
        expect(names).toContain('operator_task');
        // Both single-node and group work have the same trusted project.
        // Memory mode must not grant or revoke any local file capability.
        const project=names.filter(n=>!n.startsWith('memory_')&&!['operator_task','zeroagent','plan_update','report_progress','ask_user'].includes(n));
        expect(project.sort()).toEqual(['edit','glob','multi_edit','project_file','read','search']);
        expect(names.includes('ask_user')).toBe(mode==='full');
        expect(names.includes('memory_search')).toBe(['full','read'].includes(mode));
        expect(names.includes('memory_log')).toBe(mode==='full');
        expect(JSON.stringify(messages).includes('FROST-ORCHARD-731')).toBe(mode!=='off');
        expect(state.recalls.length>count).toBe(mode!=='off');
        expect(state.entries.map(e=>e.body.kind).sort()).toEqual(['insight','task']);
        expect(state.snapshots.filter(s=>s.body.trigger==='session_end')).toHaveLength(1);
      }
      const afterCommand=reqs[2].messages;
      expect(afterCommand.filter(m=>m.role==='tool'&&m.content.includes(marker))).toHaveLength(1);
      expect(afterCommand.at(-1).content).toContain('already tracks this assignment');
      expect(state.managed.id).toBeTruthy();
      expect(afterCommand.at(-1).content).toContain('k:'+state.managed.id);
      expect(state.snapshots.some(s=>s.body.trigger==='stop')).toBe(true);
      expect(state.sessions.every(s=>s===srv.solution.agent_solution_id)).toBe(true);
      expect(state.entries[0].solution).toBe(srv.solution.agent_solution_id);
      expect(state.entries.find(e=>e.body.kind==='insight').body.title).toBe('Проверка консоли');
      expect(state.managed.status).toBe('done');
      expect(state.snapshots.at(-1).body.data.commands).toEqual([{cmd:'operator_task command',failed:false}]);
      expect(JSON.stringify([state.snapshots,state.entries,state.recalls])).not.toContain(marker);
    },{script:true,memory:srv,operatorListen:'127.0.0.1:0'});
  }finally{srv.stop()}
});

for(const retry of [false,true])test('external file stays private while the memory session closes, retry '+retry,async({page},info)=>{
  test.setTimeout(65000);
  const srv=await fixture(), state=srv.state, marker='private-'+randomUUID();
  state.features=['m6','snapshot','recall_timeout'];
  state.closures=[];
  state.offline=retry;
  const path=info.outputPath('outside.csv');
  writeFileSync(path,marker);
  const ask=async text=>{
    const input=page.getByLabel('Задача',{exact:true});
    await input.fill(text);
    await input.press('Enter');
  };
  try{
    await withLocalModel(page,info,()=>({index:0,id:'read',type:'function',
      function:{name:'read',arguments:JSON.stringify({path})}}),async({ready})=>{
      await ask('/memory full');
      await page.getByRole('button',{name:'Да (y)',exact:true}).click();
      await ready();
      const mode=page.getByLabel('Режим работы');
      await mode.selectOption('unattended');
      await expect(mode).toHaveValue('unattended');
      await ask('Прочитай файл для отчёта.');
      await expect(page.locator('.feed')).toContainText('Ответ принят',{timeout:15000});
      await ready();
      const first=state.first=state.session;
      expect(state.closures).toEqual([{id:first.id,body:{ended:true}}]);
      expect(state.snapshots).toHaveLength(0);
      if(retry){
        state.offline=false;
        await expect(mode).toHaveValue('unattended');
        await ask('Сравни материалы снова.');
        await expect.poll(()=>state.closures.length,{timeout:15000}).toBe(3);
        await ready();
        expect(state.closures.filter(x=>x.id===first.id)).toHaveLength(2);
        expect(state.closures.every(x=>JSON.stringify(x.body)==='{"ended":true}')).toBe(true);
        expect(state.snapshots).toHaveLength(0);
      }
      expect(JSON.stringify(state)).not.toContain(marker);
      expect(JSON.stringify(state)).not.toContain('outside.csv');
    },{memory:srv});
  }finally{srv.stop()}
});

test('project memory keeps the working directory, transfer draft, rights and persistent disconnect separate',async({page},info)=>{
  test.setTimeout(80000);
  const srv=await fixture(), group=srv.solution.agent_solution_id;
  const home=info.outputPath('profile'),cwd=info.outputPath('book');
  const link=resolve(cwd,'.zeroaimemory/solution.toml'),book=resolve(cwd,'README.md');
  mkdirSync(cwd,{recursive:true});
  writeFileSync(book,'already here');
  const button=name=>page.getByRole('button',{name,exact:true});
  const modal=page.getByRole('dialog'),infoBar=page.locator('.info');
  const connect='Подключить ZeroAIMemory', settings='Настройки ZeroAIMemory';
  const input=page.getByLabel('Задача',{exact:true}),question=page.locator('.answer');
  const confirm=async text=>{await expect(question).toContainText(text);await button('Да (y)').click()};
  let calls=0;
  const unexpected=(_,r)=>{calls++;r.end()};
  const access=modal.getByLabel('Доступ к памяти проекта');
  const transfer=modal.getByLabel('Подключить с переносом данных');
  const open=async name=>{
    const menu=button('Меню');
    if(await menu.isVisible())await menu.click();
    await button(name).click();
  };
  try{
    await withLocalModel(page,info,unexpected,async({ready})=>{
      await open(connect);
      await button('Подключить сервер').click();
      await modal.getByLabel('Адрес сервера').fill(srv.address);
      await modal.getByLabel('Токен агента').fill(srv.token);
      if(process.platform==='win32')await modal.getByLabel('Запомнить в Windows').check();
      await modal.getByRole('button',{name:'Подключить',exact:true}).click();
      await expect(infoBar).toContainText('выберите решение');
      await ready();
      await expect(modal).toHaveAccessibleName(connect);
      await transfer.check();
      await expect(access).toHaveValue('full');
      await transfer.uncheck();
      await expect(access).toHaveValue('read');
      await page.keyboard.press('Escape');
      await input.fill('Не потеряй черновик');
      await input.press('Enter');
      await expect(modal).toHaveAccessibleName(connect);
      await expect(access).toHaveValue('read');
      await page.keyboard.press('Escape');
      await expect(input).toHaveValue('Не потеряй черновик');
      await input.fill('');
      await page.setViewportSize({width:360,height:740});
      // Let the ready event arrive while the command POST is still in flight.
      // Delay delivery to the app without intercepting the event stream
      // or the next request for project details in the browser.
      await page.evaluate(()=>{
        const original=window.fetch;
        const gate=new Promise(resolve=>{window.releaseMemoryReply=resolve});
        window.fetch=async (url,...args)=>{
          if(new URL(url,document.baseURI).href!==new URL('./api/act',document.baseURI).href)
            return original.call(window,url,...args);
          window.fetch=original;
          const response=await original.call(window,url,...args);
          await gate;
          return response;
        };
      });
      try{
        await open('Полный доступ');
        await expect(page.locator('.feed')).toContainText('/memory full');
        await expect(page.locator('.badge')).toHaveText('Готов к работе');
        await expect(modal).toHaveCount(0);
      }finally{
        await page.evaluate(()=>{window.releaseMemoryReply();delete window.releaseMemoryReply});
      }
      await expect(modal).toHaveAccessibleName(connect);
      await expect(access).toHaveValue('full');
      const picker=modal.getByLabel('Решение проекта');
      await expect(picker).toHaveValue('new');
      await picker.selectOption(group);
      await transfer.check();
      await page.screenshot({path:info.outputPath('connect.png')});
      expect(await modal.evaluate(e=>e.scrollWidth<=e.clientWidth)).toBe(true);
      await button('Подготовить перенос').click();
      await confirm(group);
      await confirm('Включить поиск и запись');
      await expect(modal).toHaveAccessibleName('Задание агенту на перенос');
      const source=modal.getByLabel('Текст задания на перенос');
      await expect(button('Обновить карту кода перед переносом')).toHaveCount(0);
      await expect(source).toHaveValue('ZeroAIMemory <img src=x> '+group);
      await expect(modal.locator('img')).toHaveCount(0);
      await page.screenshot({path:info.outputPath('transfer.png')});
      await button('В черновик bfg').click();
      await expect(input).toHaveValue(/Перенеси в ZeroAIMemory/);
      const draft=await input.inputValue();
      expect(draft).toContain('memory_search с непустым query');
      expect(draft).toContain('Один запрос на тему');
      expect(draft).toContain('written и unchanged');
      for(const field of ['memory_log','data.refs.files','memory_write','kind=changelog','.zeroaimemory','feat, fix, refactor, docs, research, ops, other'])expect(draft).toContain(field);
      for(const value of [srv.token,srv.address,group,'<img'])expect(draft.includes(value)).toBe(false);
      expect(readFileSync(book,'utf8')).toBe('already here');
      const binding=readFileSync(link,'utf8');
      expect(binding).toContain(group);
      await open(settings);
      await expect(access).toHaveValue('full');
      await transfer.check();
      srv.state.badAssignment=true;
      await button('Подготовить перенос').click();
      await expect(modal).toContainText('Сервер не вернул');
      await expect(button('В черновик bfg')).toBeDisabled();
      await page.keyboard.press('Escape');
      srv.state.badAssignment=false;
      await expect(input).toHaveValue(draft);
      await open(settings);
      await access.selectOption('read');
      await button('Применить').click();
      await confirm('Разрешить поиск и чтение');
      await expect(infoBar).toContainText('чтение');
      await open(settings);
      await button('Отключить для проекта').click();
      await confirm('после перезапуска');
      await expect(infoBar).toContainText('выключена для задач');
      await ready();
      expect(readFileSync(link,'utf8')).toBe(binding);
      await open(connect);
      await expect(modal).toContainText(group);
      await page.keyboard.press('Escape');
      await page.setViewportSize({width:1280,height:850});
    },{home,cwd});
    if(process.platform==='win32'){
      await withLocalModel(page,info,unexpected,async()=>{
        await expect(infoBar).toContainText('выключена для задач');
        await open(connect);
        await expect(modal).toContainText(group);
        await modal.getByRole('button',{name:'Подключить',exact:true}).click();
        await confirm('Разрешить поиск и чтение');
        await expect(infoBar).toContainText('чтение');
        await open(settings);
        await expect(access).toHaveValue('read');
        await page.keyboard.press('Escape');
      },{home,cwd,trusted:true});
      await withLocalModel(page,info,unexpected,async({ready})=>{
        await expect(infoBar).toContainText('Память · чтение');
        await open(settings);
        await access.selectOption('full');
        await button('Применить').click();
        await confirm('сохранится');
        await expect(infoBar).toContainText('Память · полный доступ');
        await ready();
      },{home,cwd,trusted:true});
      await withLocalModel(page,info,unexpected,async()=>{
        await expect(infoBar).toContainText('Память · полный доступ');
      },{home,cwd,trusted:true});
      writeFileSync(link,readFileSync(link,'utf8')+'\n# new trust set\n');
      await withLocalModel(page,info,unexpected,async()=>{
        await expect(infoBar).toContainText('выберите доступ');
      },{home,cwd});
    }
    expect(calls).toBe(0);
  }finally{srv.stop()}
});

test('address edited in the UI, protected token, restart, no command or echo',async({page},info)=>{
  test.setTimeout(90000);
  const a=await fixture(),b=await fixture();
  const home=info.outputPath('profile'),cwd=info.outputPath('work');
  const conf=resolve(home,'config.toml'),saved=resolve(home,'ui-memory.bin');
  for(const dir of [home,cwd])mkdirSync(dir,{recursive:true});
  const original='# Keep the CLI settings\n[memory]\nurl = "'+a.address+'/"\n';
  writeFileSync(conf,original);
  const delivered=[];
  const requests=[];
  const model=createServer(async(req,res)=>{
    if(req.url==='/props')return res.end(JSON.stringify({default_generation_settings:{n_ctx:32768},total_slots:1,model_path:'/models/Qwen3.8-27B-Q4_K_M.gguf',build_info:'b7100-abc'}));
    if(req.method!=='POST')return res.end(JSON.stringify({data:[{id:'fixture',context_length:32768}]}));
    let payload='';
    for await(const part of req)payload+=part;
    if(req.url==='/apply-template')return res.end(JSON.stringify({prompt:'fixture'}));
    if(req.url.startsWith('/slots/'))return res.end('{}');
    if(req.url!=='/v1/chat/completions'){res.writeHead(404);return res.end()}
    const body=JSON.parse(payload);
    requests.push({task:payload.includes('Назови цвет неба.'),native:(body.tools||[]).map(t=>t.function?.name).filter(n=>n?.startsWith('memory')),
      guidance:payload.includes('Never run zam to access memory')});
    delivered.push({hint:payload.includes('FROST-ORCHARD-731'),leak:[a.token,b.token].some(t=>payload.includes(t))});
    res.writeHead(200,{'Content-Type':'text/event-stream'});
    for(const [delta,finish_reason] of [[{role:'assistant',content:'Ответ готов.'},null],[{},'stop']])
      res.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
    res.end('data: [DONE]\n\n');
  });
  model.listen(0,'127.0.0.1');
  await once(model,'listening');
  const env={...process.env,ZA_HOME:home,LLAMA_URL:'http://127.0.0.1:'+model.address().port};
  delete env.ZA_MEMORY_TOKEN;delete env.ZAM_TOKEN;
  const settings=page.getByRole('dialog',{name:'Подключение ZeroAIMemory'});
  const address=settings.getByLabel('Адрес сервера');
  const machine=settings.getByLabel('Имя компьютера');
  const account=settings.locator('a');
  const token=settings.getByLabel('Токен агента');
  const submit=settings.getByRole('button',{name:'Подключить',exact:true});
  const probe=settings.getByRole('button',{name:'Проверить',exact:true});
  const ready=page.locator('.badge');
  const status=settings.getByRole('status');
  const task=page.getByLabel('Задача',{exact:true});
  let child,lastId;
  const direct=data=>page.evaluate(async body=>{
    const r=await fetch('/api/memory',{method:'POST',headers:{'X-ZeroAgent':sessionStorage.getItem('zeroagent')},body:JSON.stringify(body)});
    return {code:r.status,error:r.ok?(await r.json()).error:''};
  },{id:lastId,...data});
  const errors=[],leaks=[];
  page.on('pageerror',e=>errors.push(e.name));
  page.on('request',req=>{
    if(req.url().endsWith('/api/memory')){
      const {id,action}=req.postDataJSON();
      if(action==='info')lastId=id;
    }else if([a.token,b.token].some(t=>req.url().includes(t)||req.postData()?.includes(t)))leaks.push('request');
  });
  page.on('response',async res=>{
    if(res.url().endsWith('/api/memory')){
      const body=await res.text().catch(()=>'');
      if([a.token,b.token].some(t=>body.includes(t)))leaks.push('response');
    }
  });
  const start=async()=>{
    child=spawn(process.env.BFG_TEST_BIN||'bfg',['ui'],{cwd,env,windowsHide:true});
    const lines=createInterface({input:child.stdout})[Symbol.asyncIterator]();
    const link=(await lines.next()).value,pin=(await lines.next()).value.match(/\d{8}/)[0];
    await page.addInitScript(() => window === window.top && localStorage.setItem('zero.appearance.v1', JSON.stringify({language:'ru'})));
    await page.goto(link);
    await page.getByLabel('Одноразовый код').fill(pin);
    await page.getByText('Подключиться →').click();
    await expect(page.locator('button[title="/memory project"]')).toHaveText(/(Подключить|Настройки) ZeroAIMemory/);
    await expect(ready).toHaveText('Готов к работе');
  };
  const open=async()=>{
    await expect(ready).toHaveText('Готов к работе');
    await page.getByRole('button',{name:'Подключить',exact:true}).click();
    await expect(settings).toBeVisible();
    await expect(token).toHaveValue('');
  };
  const submitTask=async text=>{
    await expect(ready).toHaveText('Готов к работе');
    await task.fill(text);
    await page.getByRole('button',{name:'Отправить',exact:true}).click();
  };
  const close=async()=>{
    await submitTask('/exit');
    await expect.poll(()=>child.exitCode,{timeout:10000}).toBe(0);
  };
  try{
    await start();
    expect(await page.evaluate(async()=> (await fetch('/api/memory',{method:'POST',body:'{}'})).status)).toBe(401);
    await open();
    await expect(address).toHaveValue(a.address);
    await expect(submit).toBeDisabled();
    await expect(machine).toHaveValue('');
    await expect(account).toHaveAttribute('href',a.address+'/#/account');
    await expect(account).toHaveAttribute('rel','noopener noreferrer');
    await expect(account).toHaveAttribute('target','_blank');
    await address.fill(a.address+'/base/');
    await expect(account).toHaveAttribute('href',a.address+'/base/#/account');
    for(const bad of ['file:///empty','https://user@example.org',a.address+'/?foo',a.address+'/#x',a.address+'/api/v1']){
      await address.fill(bad);
      await expect(account).toBeHidden();
      expect(await account.getAttribute('href')).toBeNull();
    }
    await address.fill(a.address);
    await settings.screenshot({path:info.outputPath('form.png')});
    await token.fill('wrong-'+randomUUID());
    await submit.click();
    await expect(status).toContainText('отклонил');
    await expect(settings).toBeVisible();
    await token.fill(a.token);
    await probe.click();
    await expect(status).toContainText('токен принят');
    await page.keyboard.press('Escape');
    await open();await expect(submit).toBeDisabled();
    await token.fill(a.token);
    await submit.click();
    await expect(settings).toHaveCount(0);
    await expect(page.locator('.feed')).toContainText('Подключение ZeroAIMemory проверено');
    expect(existsSync(saved)).toBe(false);
    expect((await direct({action:'forget'})).code).toBe(409);
    await page.reload();
    await open();
    await expect(submit).toBeEnabled();
    await token.fill(a.token);
    await address.fill(b.address);
    await expect(token).toHaveValue('');
    await expect(submit).toBeDisabled();
    await expect(settings).toContainText('нужен новый токен');
    expect((await direct({action:'test',url:b.address})).error).toContain('отдельный токен');
    expect(b.hits).toHaveLength(0);
    await token.fill(b.token);
    await expect(account).toHaveAttribute('href',b.address+'/#/account');
    await machine.fill('x'.repeat(129));
    await probe.click();
    await expect(status).toContainText('128');
    expect((await direct({action:'test',url:b.address,token:b.token,machine:b.token})).error).toContain('Имя компьютера');
    expect(b.hits).toHaveLength(0);
    await machine.fill('  workstation-ui  ');
    const windows=process.platform==='win32';
    if(windows)await settings.getByRole('checkbox').check();
    await submit.click();
    await expect(settings).toHaveCount(0);
    expect(b.hits.some(h=>h.ok&&h.machine==='workstation-ui')).toBe(true);
    expect(b.hits.some(h=>h.auth&&!h.ok)).toBe(false);
    expect(readFileSync(conf,'utf8')).toBe(original);
    if(windows){
      const disk=readFileSync(saved);
      expect(disk.includes(b.address)||disk.includes(b.token)||disk.includes('workstation-ui')).toBe(false);
      await close();
      await start();
    }
    await open();
    await expect(address).toHaveValue(b.address);
    await expect(machine).toHaveValue('workstation-ui');
    await probe.click();await expect(status).toContainText('токен принят');
    const access=settings.getByLabel('Доступ к памяти проекта');
    await expect(access).toHaveValue('read');
    await expect(status).toContainText('Для применения нажмите');
    await submit.click();
    await expect(settings).toHaveCount(0);
    await expect(page.locator('.feed')).toContainText('После привязки подтвердите');
    await expect(ready).toHaveText('Готов к работе');
    await expect(page.locator('.info')).toContainText('сервер настроен · выберите решение');
    const shortcut=page.locator('.info').getByRole('button',{name:/Память ·/});
    await shortcut.click();
    await expect(page.getByRole('dialog',{name:'Решение проекта'})).toBeVisible();
    await page.keyboard.press('Escape');
    const before=b.hits.length;
    await submitTask('/memory status');
    await expect.poll(()=>b.hits.length).toBeGreaterThan(before);
    await expect(ready).toHaveText('Готов к работе');
    const binding=resolve(cwd,'.zeroaimemory/solution.toml');
    const menu=page.getByRole('button',{name:'Решение проекта',exact:true});
    const picker=page.getByRole('dialog',{name:'Решение проекта'});
    const choose=async()=>{
      await menu.click();
      await expect(picker.locator('option')).toHaveCount(2);
      await picker.getByLabel('Поиск по названию').fill('естов');
      await expect(picker.locator('option')).toHaveCount(1);
      await picker.getByLabel('Доступные решения').selectOption(b.solution.agent_solution_id);
      await expect(picker).toContainText(b.solution.agent_solution_id);
      await picker.screenshot({path:info.outputPath('solution.png')});
      await picker.getByText('Привязать',{exact:true}).click();
      await expect(picker).toHaveCount(0);
    };
    const yes=page.getByText('Да (y)',{exact:true});
    const question=page.locator('.answer');
    await choose();
    await expect(question).toContainText('Доверять этой папке?');
    await yes.click();
    await expect(question).toContainText(b.solution.agent_solution_id);
    await expect(question).toContainText('[y/N]');
    await page.getByText('Нет (N)',{exact:true}).click();
    await expect(ready).toHaveText('Готов к работе');
    expect(existsSync(binding)).toBe(false);
    b.state.mismatch=true;
    await choose();
    await expect(page.locator('.feed')).toContainText('не подтвердил идентификатор');
    expect(existsSync(binding)).toBe(false);
    b.state.mismatch=false;
    await choose();
    await expect(question).toContainText(b.solution.name);
    await yes.click();
    await expect(page.locator('.feed')).toContainText('Привязка сохранена');
    await expect(question).toContainText('Разрешить поиск и чтение');
    await expect(shortcut).toContainText('подтвердите доступ');
    await expect(shortcut).toBeEnabled();
    await shortcut.click();
    await expect(page.locator('dialog.project-memory')).toContainText('доступны для просмотра');
    await page.keyboard.press('Escape');
    await expect(question).toContainText('Разрешить поиск и чтение');
    await expect(question).toContainText('[y/N]');
    await page.getByText('Нет (N)',{exact:true}).click();
    await expect(page.locator('.feed')).toContainText('Доступ проекта к памяти не предоставлен');
    await expect(ready).toHaveText('Готов к работе');
    await expect(page.locator('.info')).toContainText('сервер настроен · выберите доступ');
    await shortcut.click();
    await expect(address).toHaveValue(b.address);
    await expect(token).toHaveValue('');
    await expect(access).toHaveValue('read');
    await page.keyboard.press('Escape');
    const contents=readFileSync(binding,'utf8');
    expect(contents).toBe('agent_solution_id = "'+b.solution.agent_solution_id+'"\nname = "'+b.solution.name+'"\n');
    const viewBinding=async()=>{
      const count=b.hits.length;
      await menu.click();
      await expect(picker).toContainText(b.solution.name);
      await expect(picker.locator('output')).toHaveText(b.solution.agent_solution_id);
      await expect(picker.locator('select')).toHaveCount(0);
      await expect(picker).toContainText('Доступ на сервере не проверялся');
      expect(b.hits.length).toBe(count);
      await page.keyboard.press('Escape');
    };
    await viewBinding();
    const changed='Untrusted-'+randomUUID();
    writeFileSync(binding,contents.replace(b.solution.name,changed));
    await menu.click();
    await expect(picker).toContainText('Проверьте доверие');
    await expect(picker).not.toContainText(changed);
    await expect(picker).not.toContainText(b.solution.agent_solution_id);
    await page.keyboard.press('Escape');
    writeFileSync(binding,contents);
    expect(readFileSync(binding,'utf8')).toBe(contents);
    expect(b.state.sessions).toHaveLength(0);
    const prefs=page.getByRole('dialog',{name:'Настройки',exact:true});
    const showPrefs=async()=>{
      await expect(ready).toHaveText('Готов к работе');
      await page.getByRole('button',{name:'Настройки',exact:true}).click();
      await expect(prefs).toBeVisible();
      await expect(prefs).toContainText(windows?'Профиль Windows':'Это окно');
      for(const value of [a.address,b.address,a.token,b.token,'workstation-ui'])
        expect((await prefs.textContent()).includes(value)).toBe(false);
    };
    await showPrefs();
    await expect(prefs).toContainText('Файл привязкиЕсть · '+b.solution.name);
    await expect(prefs).toContainText('Папка уже привязана.');
    await expect(prefs).toContainText('Режим памятиВыберите доступ');
    await expect(prefs).toContainText('Сервер памятиНастроен');
    const wiki=page.getByRole('dialog',{name:'Вики кода'});
    const openWiki=()=>prefs.getByRole('button',{name:'Вики кода'}).click();
    const closeWiki=()=>wiki.getByRole('button',{name:'Закрыть вики'}).click();
    const noWiki=async()=>{
      const count=b.hits.length;
      await openWiki();
      await expect(wiki).toContainText('Выберите «Только чтение»');
      await closeWiki();
      expect(b.hits).toHaveLength(count);
    };
    await noWiki();
    const check=async text=>{
      await prefs.getByRole('button',{name:'Состояние памяти'}).click();
      await expect(page.locator('.feed')).toContainText(text);
      await showPrefs();
    };
    b.state.denied=true;
    await check('HTTP 403. Проверьте права на проект');
    b.state.denied=false;
    b.state.missing=true;
    await check('Проект есть в списке, но GET /api/v1/solutions/{id} вернул HTTP 404');
    await expect(page.locator('.feed')).toContainText(b.solution.agent_solution_id);
    b.state.missing=false;
    b.state.mismatch=true;
    await check('Не удалось проверить привязку');
    b.state.mismatch=false;
    b.state.revoked=true;
    await check('Сервер отклонил токен. Замените его');
    b.state.revoked=false;
    b.state.limited=true;
    await check('Решение доступно только для чтения. Выберите «Только чтение»');
    await prefs.getByRole('button',{name:'Полный доступ',exact:true}).click();
    await expect(question).toContainText('Включить поиск и запись');
    await yes.click();
    await expect(page.locator('.feed')).toContainText('Запись недоступна. Выберите «Только чтение»');
    await showPrefs();
    await expect(prefs).toContainText('Режим памятиВыберите доступ');
    b.state.limited=false;
    await check('Решение доступно. Выберите «Только чтение»');
    expect(b.state.sessions).toHaveLength(0);
    await prefs.getByRole('button',{name:'Память',exact:true}).click();
    await access.selectOption('full');
    await submit.click();
    await expect(question).toContainText('Включить поиск и запись');
    await expect(question).toContainText('[y/N]');
    await page.reload();
    await expect(question).toContainText('Включить поиск и запись');
    await yes.click();
    await showPrefs();
    await expect(prefs).toContainText('Режим памятиполный доступ');
    await expect(prefs).toContainText('Чтение и запись включены в этом окне.');
    await expect(page.locator('.info')).toContainText('Память · полный доступ');
    await prefs.getByRole('button',{name:'Состояние памяти'}).click();
    await expect(page.locator('.feed')).toContainText('Сервер ZeroAIMemory настроен');
    await expect(page.locator('.feed')).toContainText('Режим памяти · полный');
    await shortcut.click();
    await expect(access).toHaveValue('full');
    await page.keyboard.press('Escape');
    await showPrefs();
    b.state.missing=b.state.unlisted=true;
    await check('HTTP 404. Проекта нет в списке этого токена');
    await expect(prefs).toContainText('Режим памятиВыберите доступ');
    b.state.missing=b.state.unlisted=false;
    await check('Режим памяти · полный');
    await expect(prefs).toContainText('Режим памятиполный доступ');
    b.state.limited=true;
    await check('Доступ изменился. Память выключена для новых задач.');
    await expect(prefs).toContainText('Режим памятиВыберите доступ');
    await expect(page.locator('.info')).toContainText('сервер настроен · выберите доступ');
    expect(b.state.sessions).toHaveLength(0);
    await prefs.getByRole('button',{name:'Подсказки',exact:true}).click();
    await expect(question).toContainText('[y/N]');
    await yes.click();
    await expect(page.locator('.feed')).toContainText('Подсказки включены');
    await showPrefs();
    await expect(prefs).toContainText('Режим памятиподсказки');
    await noWiki();
    await prefs.getByRole('button',{name:'Только чтение',exact:true}).click();
    await expect(question).toContainText('[y/N]');
    await yes.click();
    await expect(page.locator('.feed')).toContainText('Чтение памяти включено');
    await showPrefs();
    await expect(prefs).toContainText('Режим памятичтение');
    await check('Решение доступно только для чтения. Для записи проверьте права токена');
    await expect(prefs).toContainText('Режим памятичтение');
    const calls=delivered.length;
    await openWiki();
    await expect(wiki).toContainText('файлов 27 · символов 140 · 1 ч назад');
    await expect(wiki.locator('details')).toHaveCount(2);
    await expect(wiki.locator('code')).toHaveText('fn render() -> <img src=x>');
    await expect(wiki.locator('img')).toHaveCount(0);
    await wiki.getByRole('button',{name:'src/lib.rs',exact:true}).click();
    await expect(wiki.locator('strong').filter({hasText:'Library'})).toBeVisible();
    const filter=wiki.getByLabel('Поиск в подборке');
    await filter.fill('RENDER');
    await expect(wiki.locator('details:visible')).toHaveCount(1);
    await expect(wiki.locator('code')).toBeVisible();
    await filter.fill('');
    await wiki.locator('summary').first().click();
    await wiki.getByRole('button',{name:'Открыть папку src/a & b'}).click();
    await expect(wiki.locator('details')).toHaveCount(1);
    expect(b.state.maps.at(-1)).toEqual(['/api/v1/code/map',b.solution.agent_solution_id,'GET','src/a & b']);
    const originalSize=page.viewportSize();
    await page.setViewportSize({width:390,height:844});
    expect(await wiki.evaluate(d=>d.scrollWidth<=d.clientWidth+1)).toBe(true);
    await wiki.screenshot({path:info.outputPath('wiki.png')});
    await page.setViewportSize(originalSize);
    const n=b.state.maps.length;
    await wiki.getByLabel('Папка в решении').fill('../outside');
    await wiki.getByRole('button',{name:'Открыть',exact:true}).click();
    await expect(wiki).toContainText('путь папки от корня проекта');
    expect(b.state.maps).toHaveLength(n);
    b.state.otherMap=true;
    const root=wiki.getByRole('button',{name:'Весь проект'});
    await root.click();
    await expect(wiki).toContainText('Проверьте подключение и доступ');
    b.state.otherMap=false;
    b.state.emptyMap=true;
    await root.click();
    await expect(wiki).toContainText('ещё нет карты');
    b.state.emptyMap=false;
    writeFileSync(binding,contents.replace(b.solution.name,changed));
    await root.click();
    await expect(wiki).toContainText('Проверьте доверие');
    writeFileSync(binding,contents);
    expect(b.state.maps).toHaveLength(n+2);
    await closeWiki();
    expect(b.state.sessions).toHaveLength(0);
    expect(delivered).toHaveLength(calls);
    await prefs.getByRole('button',{name:'Полный доступ',exact:true}).click();
    await expect(question).toContainText('Включить поиск и запись');
    await yes.click();
    await showPrefs();
    await expect(prefs).toContainText('Режим памятичтение');
    b.state.limited=false;
    await prefs.getByRole('button',{name:'Автообновление карты',exact:true}).click();
    await expect(question).toContainText('Обновлять карту в фоне');
    await expect(question).toContainText('[y/N]');
    await page.getByText('Нет (N)',{exact:true}).click();
    await expect(ready).toHaveText('Готов к работе');
    expect(b.hits.filter(h=>h.ok).every(h=>h.machine==='workstation-ui')).toBe(true);
    await page.getByLabel('Режим работы').selectOption('auto');
    await expect(page.getByLabel('Режим работы')).toHaveValue('auto');
    await showPrefs();
    await prefs.getByRole('button',{name:'Сохранить режим',exact:true}).click();
    await expect(question).toContainText('Запомнить');
    await expect(question).toContainText('[y/N]');
    await yes.click();
    await expect(page.locator('.feed')).toContainText('Режим сохранён');
    if(windows){
      await close();await start();
      await expect(page.getByLabel('Режим работы')).toHaveValue('auto');
      await viewBinding();
      await showPrefs();
      await expect(prefs).toContainText('Режим памятичтение');
      await page.keyboard.press('Escape');
      await submitTask('/memory off');
      await expect(page.locator('.info')).toContainText('выключена для задач');
      await close();await start();
      const choose=name=>question.getByRole('button',{name,exact:true}).click();
      const before=b.hits.length;
      await submitTask('Отмени до отправки.');
      await expect(question).toContainText('доступ ещё не выбран');
      await choose('Отменить задачу');
      await expect(ready).toHaveText('Готов к работе');
      await submitTask('Назови цвет неба.');
      await expect(question).toContainText('доступ ещё не выбран');
      await page.reload();
      await expect(question).toContainText('доступ ещё не выбран');
      await choose('Только чтение');
      await expect(question).toContainText('[y/N]');
      await page.getByText('Нет (N)',{exact:true}).click();
      await expect(question).toContainText('доступ ещё не выбран');
      expect(delivered).toHaveLength(0);
      expect(b.hits).toHaveLength(before);
      b.state.limited=true;
      await choose('Полный доступ');
      await expect(question).toContainText('Включить поиск и запись');
      await yes.click();
      await expect(page.locator('.feed')).toContainText('Запись недоступна');
      await expect(question).toContainText('доступ ещё не выбран');
      expect(delivered).toHaveLength(0);
      await choose('Только чтение');
      await expect(question).toContainText('[y/N]');
      await yes.click();
      await expect(page.locator('.feed')).toContainText('Чтение памяти включено');
    }else await submitTask('Назови цвет неба.');
    await expect(page.locator('.feed')).toContainText('Ответ готов.',{timeout:15000}).catch(async e=>{
      console.log(JSON.stringify({badge:await ready.innerText(),question:await question.count(),delivered,
        paths:b.hits.map(h=>h.path.split('?')[0]),events:b.state.events,sessions:b.state.sessions.length}));
      throw e;
    });
    expect(b.state.sessions).toContain(b.solution.agent_solution_id);
    expect(b.state.events).toContain('prompt');
    expect(delivered).toEqual([{hint:true,leak:false}]);
    expect(requests[0].task).toBe(true);
    expect(requests[0].guidance).toBe(true);
    expect(requests[0].native.sort()).toEqual(['memory_code','memory_read','memory_search','memory_tree']);
    await expect(page.locator('.feed')).toContainText(/ZeroAIMemory · Подсказки для модели · ≈[1-9]/);
    await expect(page.locator('.feed')).not.toContainText('FROST-ORCHARD-731');
    await expect(page.locator('.info')).toContainText('Память · чтение');
    expect(a.state.sessions).toHaveLength(0);
    if(windows){
      await close();await start();
      await expect(page.locator('.info')).toContainText('Память · чтение');
      await submitTask('/memory off');
      await expect(page.locator('.info')).toContainText('выключена для задач');
      await close();await start();
      await submitTask('Первый локальный вопрос.');
      await question.getByRole('button',{name:'Без памяти',exact:true}).click();
      await expect(page.locator('.feed')).toContainText('Задача без ZeroAIMemory');
      await expect(ready).toHaveText('Готов к работе');
      await expect(page.locator('.info')).toContainText('выключена для задач');
      await submitTask('Второй локальный вопрос.');
      await expect.poll(()=>delivered.length).toBe(3);
      expect(delivered.slice(1)).toEqual(Array(2).fill({hint:false,leak:false}));
      expect(requests.slice(1).map(r=>r.native)).toEqual([[],[]]);
    }
    await showPrefs();
    await prefs.getByRole('button',{name:'Отозвать доверие',exact:true}).click();
    await expect(question).toContainText('Отозвать доверие к этой папке?');
    await yes.click();
    await showPrefs();
    await expect(prefs).toContainText('Файл привязкиНужно доверие');
    await expect(prefs).toContainText('Режим памятиПодтвердите доверие');
    await expect(prefs).not.toContainText(b.solution.name);
    await page.keyboard.press('Escape');
    await expect(page.getByLabel('Режим работы')).toHaveValue('ask');
    await page.setViewportSize({width:360,height:720});
    await submitTask('/memory setup');
    await expect(settings).toBeVisible();
    await expect(token).toHaveValue('');
    expect(await settings.evaluate(d=>d.scrollWidth<=d.clientWidth)).toBe(true);
    await expect(submit).toBeInViewport({ratio:1});
    await expect(settings.locator('.forget')).toBeInViewport({ratio:1});
    await settings.screenshot({path:info.outputPath('mobile.png')});
    await settings.getByRole('button',{name:'Отключить',exact:true}).click();
    await settings.getByText('Да, отключить').click();
    await expect(settings).toHaveCount(0);
    expect(existsSync(saved)).toBe(false);
    const state=await page.evaluate(()=>[document.body.innerText,JSON.stringify(sessionStorage),JSON.stringify(localStorage)].join(' '));
    expect([a.token,b.token].some(t=>state.includes(t))).toBe(false);
    expect(leaks).toEqual([]);expect(errors).toEqual([]);
    await close();
  }finally{if(child?.exitCode===null)child.kill();a.stop();b.stop();model.closeAllConnections();model.close()}
});


for(const [prompt,select] of [
  ['Доделывай',true],
  ['Продолжай!',true],
  ['Вижу недоделанные задачи, доделай',false],
  ['Продолжай, но только чтение',false],
])test('continuation has no new memory card · '+prompt,async({page},info)=>{
  test.setTimeout(40000);
  const srv=await fixture(), state=srv.state, requests=[];
  state.features=['m6','snapshot','recall_timeout'];
  state.task={id:'00000000000000000000000001',space_id:srv.solution.space_id,kind:'task',rev:3,
    status:'in_progress',data:{next_step:'Check existing work. '.repeat(15)+'original-step'}};
  const input=page.getByLabel('Задача',{exact:true});
  const send=async text=>{await input.fill(text);await input.press('Enter')};
  try{
    await withLocalModel(page,info,(messages,res)=>{
      const n=requests.push(JSON.stringify(messages));
      if(n<3)return {index:0,id:'case'+n,type:'function',function:{name:'plan_update',
        arguments:JSON.stringify({items:[{step:'Verify',status:n===1?'in_progress':'completed'}]})}};
      res.writeHead(200,{'Content-Type':'text/event-stream'});
      for(const [delta,finish_reason] of [[{role:'assistant',content:'VERIFIED'},null],[{},'stop']])
        res.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
      res.end('data: [DONE]\n\n');
    },async({ready})=>{
      await send('/memory full');await page.getByRole('button',{name:'Да (y)'}).click();await ready();
      await send(prompt);
      await expect(page.locator('.feed')).toContainText('VERIFIED',{timeout:15000});
      await ready();
      expect(state.entries.filter(e=>e.body.kind==='task').map(e=>e.body.title)).toEqual([]);
      expect(requests[0]).toContain(prompt);
      const note=state.snapshots.at(-1).body.data;
      expect(note.compact_summary).toContain('Follow-up '+prompt);
      if(select){
        expect(requests[0]).toContain('original-step');
        expect(note.compact_summary).toContain('Selected memory task');
        expect(note.compact_summary).toContain('k:'+state.task.id);
      }else{
        expect(note.compact_summary).not.toContain('Selected memory task');
      }
    },{script:true,memory:srv});
  }finally{srv.stop()}
});

for(const [lostResponse,command] of [[false,'/resume'],[true,'/resume'],[false,'Доделывай']])test('full memory publishes an unlinked plan before the next reply and resumes the same card via '+command+', lost response '+lostResponse,async({page},info)=>{
  test.setTimeout(50000);
  const srv=await fixture(), state=srv.state;
  state.features=['m6','snapshot','recall_timeout'];
  state.lostResponse=lostResponse;
  const prompt='Проверь оба примера и сообщи результат';
  const step='Check both examples';
  const send=async text=>{
    const input=page.getByLabel('Задача',{exact:true});
    await input.fill(text);await input.press('Enter');
  };
  const button=name=>page.getByRole('button',{name,exact:true});
  let n=0;
  try {
    await withLocalModel(page,info,(_,res)=>{
      ++n;
      if(lostResponse && n===2)return {index:0,id:'case'+n,type:'function',function:{name:'memory_log',
        arguments:JSON.stringify({kind:'task',title:prompt,body:'Inspect both examples.'})}};
      if(n===1||n===(lostResponse?4:3))return {index:0,id:'case'+n,type:'function',function:{name:'plan_update',
        arguments:JSON.stringify({items:[{step,status:n===1?'in_progress':'completed'}]})}};
      res.writeHead(200,{'Content-Type':'text/event-stream'});
      if(n===(lostResponse?3:2)){res.write(': pending\n\n');return;}
      for(const [delta,finish_reason] of [[{role:'assistant',content:'VERIFIED'},null],[{},'stop']])
        res.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
      res.end('data: [DONE]\n\n');
    },async({ready})=>{
      await send('/memory full');await button('Да (y)').click();await ready();
      await send(prompt);
      await expect.poll(()=>n,{timeout:15000}).toBe(lostResponse?3:2);
      expect(state.managed).toMatchObject({status:'in_progress',rev:2,data:{next_step:step}});
      expect(state.entries[0].body.title).toBe(prompt);
      const id=state.managed.id;
      await button('Пауза').click();await ready();
      expect(state.managed.status).toBe('in_progress');
      expect(state.snapshots.at(-1).body.data.compact_summary).toContain('k:'+id);
      await send(command);
      if(command==='/resume'){
        const row=page.locator('.choices details');
        await row.locator('summary').click();
        await row.getByRole('button',{name:/Продолжить/}).click();
      }
      await expect(page.locator('.feed')).toContainText('VERIFIED');
      await ready();
      expect(state.entries).toHaveLength(1);
      expect(state.managed).toMatchObject({status:'done',rev:3,id});
    },{script:true,memory:srv});
  }finally{srv.stop()}
});

for(const limited of [false,true]){
  test('existing solution follows verified project access after trust '+(limited?'read':'write'),async({page},info)=>{
    const srv=await fixture();
    srv.state.limited=limited;
    try{
      await withLocalModel(page,info,()=>{throw Error('No model expected')},async({ready})=>{
        await ready();
        const menu=page.getByRole('button',{name:'Меню',exact:true});
        if(await menu.isVisible())await menu.click();
        await page.getByRole('button',{name:'Настройки ZeroAIMemory',exact:true}).click();
        const status=page.locator('dialog.project-memory output[role="status"]').first();
        await expect(status).toContainText(limited?'Только чтение':'Полный доступ');
        await page.keyboard.press('Escape');
        await ready();
      },{memory:srv});
    }finally{srv.stop()}
  });
}

test('Connect validates project permissions before replacing the profile',async({page},info)=>{
  test.setTimeout(40000);
  const srv=await fixture();
  try{
    await withLocalModel(page,info,()=>{throw Error('unexpected model request')},async()=>{
      const task=page.getByLabel('Задача',{exact:true});
      await task.fill('/memory setup');await task.press('Enter');
      const modal=page.getByRole('dialog',{name:'Подключение ZeroAIMemory'});
      const save=modal.getByRole('button',{name:'Подключить',exact:true});
      const status=modal.getByRole('status');
      await modal.getByLabel('Доступ к памяти проекта').selectOption('full');
      const refused=async text=>{
        await save.click();
        await expect(status).toContainText(text);
        await expect(status).toContainText('Подключение не изменилось');
        await expect(save).toBeEnabled();
      };
      srv.state.identity='FixtureUser';
      srv.state.unlisted=true;
      const start=srv.hits.length;
      await refused('Текущего проекта нет в списке токена');
      expect(srv.hits.slice(start).map(h=>h.path)).toEqual(['/api/v1/health','/api/v1/spaces']);
      srv.state.unlisted=false;
      srv.state.limited=true;
      await refused('Запись недоступна');
      srv.state.limited=false;
      srv.state.denied=true;
      await refused('HTTP 403');
      srv.state.denied=false;
      srv.state.missing=true;
      await refused('Проект есть в списке, но GET');
      srv.state.missing=false;
      srv.state.unlisted=true;
      await modal.getByLabel('Доступ к памяти проекта').selectOption('off');
      await save.click();
      await expect(modal).toHaveCount(0);
      await expect(page.locator('.feed')).toContainText('Подключён только сервер');
      await expect(page.locator('.feed')).not.toContainText('FixtureUser');
      expect(srv.state.sessions).toHaveLength(0);
    },{memory:srv});
  }finally{srv.stop()}
});

test('connection test identifies the account and checks the trusted link locally',async({page},info)=>{
  test.setTimeout(35000);
  const srv=await fixture();
  try{
    await withLocalModel(page,info,()=>{throw Error('unexpected model request')},async()=>{
      const task=page.getByLabel('Задача',{exact:true});
      await task.fill('/memory setup');await task.press('Enter');
      const modal=page.getByRole('dialog',{name:'Подключение ZeroAIMemory'});
      const probe=modal.getByRole('button',{name:'Проверить',exact:true});
      const status=modal.getByRole('status');
      await expect(probe).toBeVisible();
      const start=srv.hits.length;
      srv.state.identity='FixtureUser';
      srv.state.unlisted=true;
      await probe.click();
      await expect(status).toContainText('Аккаунт · FixtureUser');
      await expect(status).toContainText('Текущего проекта нет в списке токена');
      await expect(status).toHaveClass('warn');
      srv.state.identity=srv.token;
      srv.state.unlisted=false;
      await probe.click();
      await expect(status).toContainText('Текущий проект есть в списке токена');
      await expect(status).not.toContainText(srv.token);
      await expect(status).toHaveClass('ok');
      expect(srv.hits.slice(start).map(h=>h.path)).toEqual([
        '/api/v1/health','/api/v1/spaces','/api/v1/health','/api/v1/spaces'
      ]);
      await page.keyboard.press('Escape');
      await expect(page.locator('.feed')).not.toContainText('FixtureUser');
    },{memory:srv});
  }finally{srv.stop()}
});

test('one memory failure keeps the pending task and offers a retry without repeating consent',async({page},info)=>{
  test.setTimeout(45000);
  const srv=await fixture(),seen=[];
  srv.state.missing=srv.state.unlisted=true;
  try{
    await withLocalModel(page,info,(messages,res,tools)=>{
      seen.push({messages,tools:tools.map(t=>t.function.name)});
      res.writeHead(200,{'Content-Type':'text/event-stream'});
      for(const [delta,finish_reason] of [[{role:'assistant',content:'Ответ готов'},null],[{},'stop']])
        res.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
      res.end('data: [DONE]\n\n');
    },async({ready})=>{
      const task=page.getByLabel('Задача',{exact:true}),question=page.locator('form.answer');
      const choose=name=>question.getByRole('button',{name,exact:true}).click();
      const original='Объясни термин фазовый переход';
      await task.fill(original);await task.press('Enter');
      await choose('Полный доступ');
      await choose('Да (y)');
      const retry=question.getByRole('button',{name:'Повторить проверку',exact:true});
      await expect(retry).toBeVisible();
      await expect(question).toContainText('HTTP 404');
      await expect(question).toContainText(srv.solution.agent_solution_id);
      await expect(question).not.toContainText('доступ ещё не выбран');
      const attempts=()=>srv.hits.filter(h=>h.path==='/api/v1/solutions').length;
      const before=attempts();
      await retry.click();
      await expect.poll(attempts).toBe(before+1);
      await expect(retry).toBeVisible();
      await expect(page.locator('.feed')).not.toContainText('HTTP 404');
      expect(seen).toHaveLength(0);
      srv.state.missing=srv.state.unlisted=false;
      await retry.click();
      await expect(page.locator('.feed')).toContainText('Ответ готов');
      await ready();
      expect(seen).toHaveLength(1);
      expect(JSON.stringify(seen[0].messages)).toContain(original);
      expect(seen[0].tools).toEqual(expect.arrayContaining(['memory_read','memory_log']));
    },{memory:srv});
  }finally{srv.stop()}
});

test('a failed status check preserves consent for the next task but explicit off wins',async({page},info)=>{
  test.setTimeout(45000);
  const srv=await fixture(),seen=[];
  try{
    await withLocalModel(page,info,(messages,res,tools)=>{
      seen.push(tools.map(t=>t.function.name));
      res.writeHead(200,{'Content-Type':'text/event-stream'});
      for(const [delta,finish_reason] of [[{role:'assistant',content:'Ответ '+seen.length},null],[{},'stop']])
        res.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
      res.end('data: [DONE]\n\n');
    },async({ready})=>{
      const task=page.getByLabel('Задача',{exact:true}),feed=page.locator('.feed');
      const send=async v=>{await task.fill(v);await task.press('Enter')};
      await send('/memory full');
      await page.getByRole('button',{name:'Да (y)',exact:true}).click();
      await ready();
      srv.state.missing=srv.state.unlisted=true;
      await send('/memory status');
      await expect(feed).toContainText('HTTP 404');
      await ready();
      await send('Отменённая задача');
      const question=page.locator('form.answer');
      await expect(question).toContainText('HTTP 404');
      await question.getByRole('button',{name:'Отменить задачу',exact:true}).click();
      await expect(feed).toContainText('Задача отменена до передачи модели');
      await ready();
      expect(seen).toHaveLength(0);
      await send('Назови третий день недели без обращения к памяти');
      await expect(question).toContainText('HTTP 404');
      await question.getByRole('button',{name:'Без памяти',exact:true}).click();
      await expect.poll(()=>seen.length).toBeGreaterThan(0);
      await ready();
      expect(seen[0]).not.toContain('memory_search');
      expect(seen[0]).not.toContain('memory_log');
      const resumed=seen.length;
      srv.state.missing=srv.state.unlisted=false;
      await send('Назови первый день недели');
      await expect.poll(()=>seen.length).toBeGreaterThan(resumed);
      await ready();
      expect(seen[resumed]).toEqual(expect.arrayContaining(['memory_read','memory_log']));
      // A stale project route must not be interpreted as a grant from the list.
      srv.state.missing=true;
      await send('/memory status');
      await expect(feed).toContainText('Проект есть в списке, но GET');
      await ready();
      await send('Проверка расхождения маршрутов');
      await expect(question).toContainText('Проект есть в списке, но GET');
      await question.getByRole('button',{name:'Отменить задачу',exact:true}).click();
      await ready();
      srv.state.missing=false;
      await send('/memory off');
      await expect(feed.getByText('Память выключена для новых задач.',{exact:true})).toBeVisible();
      await ready();
      await send('/memory status');
      await expect(feed).toContainText('Решение доступно. Выберите');
      await ready();
      const before=seen.length;
      await send('Назови второй день недели');
      await expect.poll(()=>seen.length).toBeGreaterThan(before);
      await ready();
      expect(seen[before]).not.toContain('memory_search');
      expect(seen[before]).not.toContain('memory_log');
    },{memory:srv});
  }finally{srv.stop()}
});

test('adding a linked folder only asks for trust before the first task and records recall',async({page},info)=>{
  const srv=await fixture();
  const path=info.outputPath('already-linked');
  const link=resolve(path,'.zeroaimemory','solution.toml');
  const data='agent_solution_id="'+srv.solution.agent_solution_id+'"\nname="Test"\n';
  mkdirSync(resolve(path,'.zeroaimemory'),{recursive:true});
  writeFileSync(link,data,{flag:'wx'});
  const seen=[];
  try{
    await withLocalModel(page,info,(messages,res)=>{
      seen.push(JSON.stringify(messages));
      res.writeHead(200,{'Content-Type':'text/event-stream'});
      for(const [delta,finish_reason] of [[{role:'assistant',content:'Ответ готов'},null],[{},'stop']])
        res.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
      res.end('data: [DONE]\n\n');
    },async({ready})=>{
      const input=page.getByLabel('Задача',{exact:true});
      const send=async text=>{await input.fill(text);await input.press('Enter')};
      await send('/project open');
      await page.locator('#answer').fill(path);
      await page.getByText('Ответить',{exact:true}).click();
      await expect(page.locator('.answer')).toContainText('Сохранить оба пути');
      await page.getByText('Да (y)',{exact:true}).click();
      await expect(page.locator('.path strong')).toHaveText('already-linked');
      await ready();
      const before=srv.state.recalls.length;
      await send('Расскажи о календарях');
      await expect(page.locator('.answer')).toContainText('[y/N]');
      expect(srv.state.recalls.length).toBe(before);
      await page.getByText('Да (y)',{exact:true}).click();
      await expect(page.locator('.feed')).toContainText('Ответ готов');
      await ready();
      expect(seen.join(' ')).toContain('FROST-ORCHARD-731');
      expect(srv.state.recalls.length).toBeGreaterThan(before);
      expect(readFileSync(link,'utf8')).toBe(data);
      await send('/exit');
      await expect(page.locator('.path strong')).toHaveText('workspace');
      await ready();
    },{memory:srv});
  }finally{srv.stop()}
});
