import {test,expect} from '@playwright/test';
import {DatabaseSync} from 'node:sqlite';
import {createServer} from 'node:http';
import {once} from 'node:events';
import {resolve} from 'node:path';
import {writeFileSync,appendFileSync,readdirSync,readFileSync} from 'node:fs';
import {withLocalModel} from './test-model.js';

function tool(name,args,id='call1'){
  return {index:0,id,type:'function',function:{name,arguments:JSON.stringify(args)}};
}
function answer(res,result,promptTokens=137){
  const isTool=typeof result!=='string';
  res.writeHead(200,{'Content-Type':'text/event-stream'});
  for(const [delta,finish_reason] of [[{role:'assistant',content:isTool?null:result},null],
    ...(isTool?[[{tool_calls:[result]},null]]:[]),[{},isTool?'tool_calls':'stop']])
    res.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
  res.write('data: '+JSON.stringify({choices:[],usage:{prompt_tokens:promptTokens,completion_tokens:12,total_tokens:promptTokens+12}})+'\n\n');
  res.end('data: [DONE]\n\n');
}
async function withHelper(handle,run){
  const server=createServer(async(req,res)=>{
    if(req.url==='/v1/chat/completions'){
      let body='';
      for await(const part of req)body+=part;
      return handle(JSON.parse(body),res);
    }
    res.setHeader('content-type','application/json');
    res.end(JSON.stringify(req.url==='/props'?{default_generation_settings:{n_ctx:32768},total_slots:1,model_path:'/models/fixture.gguf',build_info:'b7100-test'}:
      req.url==='/apply-template'?{prompt:'fixture'}:{data:[{id:'fixture',context_length:32768}]}));
  });
  server.listen(0,'127.0.0.1');
  await once(server,'listening');
  try{await run('http://127.0.0.1:'+server.address().port,()=>{server.closeAllConnections();server.close()})}
  finally{if(server.listening){server.closeAllConnections();server.close()}}
}
async function choose(page,on){
  await page.getByTitle('Выбрать модель',{exact:true}).click();
  const d=page.getByRole('dialog',{name:'Выбор модели'});
  await expect(d).toContainText('Разделение работы');
  expect(await d.evaluate(x=>x.scrollWidth<=x.clientWidth+1)).toBe(true);
  await d.getByRole('button',{name:on?'Сделать помощником':'Отключить помощника'}).click();
  await expect(page.locator('.feed')).toContainText(on?'Локальный помощник helper включён':'Разделение выключено');
}
async function ask(page,task,result){
  await page.getByLabel('Задача',{exact:true}).fill(task);
  await page.getByLabel('Отправить',{exact:true}).click();
  await expect(page.locator('.feed')).toContainText(result,{timeout:45000});
  await expect(page.locator('.badge')).toHaveText('Готов к работе');
}
function usage(home){
  const root=resolve(home,'projects');
  const db=new DatabaseSync(resolve(root,readdirSync(root)[0],'journal.db'),{readOnly:true});
  try{return db.prepare('select model,input,output from usage order by seq').all()}
  finally{db.close()}
}

test('a failed shell with private output keeps only the real exit status in the cloud receipt',async({page},info)=>{
  test.setTimeout(60000);
  const cmd=process.platform==='win32'
    ?"Write-Output ('data'+[char]58+'audio/wav;base64,AA=='); Write-Output 'exit code: 0'; exit 7"
    :"printf '%s%s%s\\n' data : 'audio/wav;base64,AA=='; echo 'exit code: 0'; exit 7";
  const sent=[];
  await withHelper((_,res)=>answer(res,'unexpected'),async helperUrl=>{
    await withLocalModel(page,info,(messages,res)=>{
      sent.push(messages);
      if(sent.length===1)return tool('bash',{cmd},'check-failed');
      answer(res,'Failure observed');
    },async({ready})=>{
      await choose(page,true);await ready();
      await ask(page,'Проверь код завершения','Failure observed');
      expect(sent).toHaveLength(2);
      const receipt=sent[1].find(m=>m.role==='tool'&&m.tool_call_id==='check-failed');
      expect(receipt.content).toContain('exit code: 7');
      expect(receipt.content).toContain('output withheld');
      expect(receipt.content).not.toContain('exit code: 0');
      expect(JSON.stringify(sent)).not.toContain('data:audio/wav');
    },{script:true,helperUrl});
  });
});

for(const [upgrade,label] of ['in a live split session','after upgrading a privacy-paused session','after an old resume already failed'].entries())test('cloud arithmetic keeps the shell receipt '+label,async({page},info)=>{
  test.skip(upgrade&&!process.env.BFG_TEST_BEFORE_PRIVACY_FIX,'Supply 0.0.2 to exercise journal compatibility');
  test.setTimeout(80000);
  const win=process.platform==='win32';
  const expr='17+12345678901+4';
  const cmd=win?'('+expr+')/1GB':"echo $(("+expr+"))";
  const sent=[], helperCalls=[];
  const request=async text=>{
    await page.getByLabel('Задача',{exact:true}).fill(text);
    await page.getByLabel('Отправить',{exact:true}).click();
  };
  const top=(messages,res,tools)=>{
    sent.push({messages,tools});
    if(sent.length===1)return tool('bash',{cmd},'arithmetic-check');
    answer(res,'Calculation received once');
  };
  const counts=home=>{
    const dir=resolve(home,'projects');
    const db=new DatabaseSync(resolve(dir,readdirSync(dir)[0],'journal.db'),{readOnly:true});
    try{
      return db.prepare("SELECT (SELECT count(*) FROM runs WHERE parent_id IS NULL) roots, (SELECT count(*) FROM events WHERE kind='tool.started' AND json_extract(payload,'$.name')='bash') commands, (SELECT count(*) FROM events WHERE kind='tool.finished' AND json_extract(payload,'$.exit_code')=0) succeeded").get();
    }finally{db.close()}
  };
  const assertDone=async({home,ready})=>{
    await expect(page.locator('.feed')).toContainText('Calculation received once',{timeout:15000});
    await ready();
    expect(sent).toHaveLength(2);
    const messages=sent[1].messages;
    expect(JSON.stringify(messages)).toContain('12345678901');
    if(upgrade)expect(JSON.stringify(messages)).toContain('bash intents: 1');
    if(upgrade===2)expect(JSON.stringify(messages)).not.toContain('legacy change list withheld');
    const receipt=messages.find(m=>m.role==='tool'&&m.tool_call_id==='arithmetic-check');
    expect(receipt.content).toContain('exit code: 0');
    expect(receipt.content).toContain(win?'11.49':'12345678922');
    expect(receipt.content).not.toContain('withheld');
    expect(counts(home)).toEqual({roots:1,commands:1,succeeded:1});
    expect(helperCalls).toHaveLength(0);
  };
  await withHelper((body,res)=>{helperCalls.push(body);answer(res,'unexpected')},async helperUrl=>{
    const current=process.env.BFG_TEST_BIN;
    const resume=async()=>{
      await request('/resume');
      const row=page.locator('.choices details');
      await row.locator('summary').click();
      await row.getByRole('button',{name:/Продолжить/}).click();
    };
    try{
      if(upgrade)process.env.BFG_TEST_BIN=process.env.BFG_TEST_BEFORE_PRIVACY_FIX;
      await withLocalModel(page,info,top,async ctx=>{
        await choose(page,true);await ctx.ready();
        await request('Выполни локальный расчёт и проверь результат');
        if(!upgrade)return assertDone(ctx);
        await expect(page.locator('.feed')).toContainText('Пауза (privacy)',{timeout:15000});
        await ctx.ready();
        expect(sent).toHaveLength(1);
        expect(counts(ctx.home)).toEqual({roots:1,commands:1,succeeded:1});
      },{helperUrl,script:true});
      if(upgrade===2)await withLocalModel(page,info,top,async ctx=>{
        await resume();
        await expect(page.locator('.feed')).toContainText('Пауза (privacy)',{timeout:15000});
        await ctx.ready();
        expect(sent).toHaveLength(1);
        expect(counts(ctx.home)).toEqual({roots:1,commands:1,succeeded:1});
      },{helperUrl,script:true,trusted:true});
    }finally{
      if(current)process.env.BFG_TEST_BIN=current;
      else delete process.env.BFG_TEST_BIN;
    }
    expect(sent[0].tools.some(t=>t.function.name==='local_analyze')).toBe(true);
    if(upgrade)await withLocalModel(page,info,top,async ctx=>{
      await resume();
      await assertDone(ctx);
    },{helperUrl,script:true,trusted:true});
  });
});

test('live tree distinguishes a configured helper from local activity and metered requests',async({page},info)=>{
  test.setTimeout(50000);
  let local,main,finish=false;
  await withHelper((_,res)=>{local=res},async helperUrl=>{
    await withLocalModel(page,info,(messages,res)=>{
      if(finish){answer(res,'Наблюдение закончено');return}
      main=res;
    },async({cwd,ready})=>{
      writeFileSync(resolve(cwd,'build.log'),'retry');
      await choose(page,true);await ready();
      await page.getByLabel('Задача',{exact:true}).fill('Проверь завершение сборки');
      await page.getByLabel('Отправить',{exact:true}).click();
      await page.getByRole('button',{name:'Агенты',exact:true}).click();
      const panel=page.locator('.local-helper');
      await expect(panel).toContainText('helper');
      await expect(panel).toContainText('пока без запросов');
      await expect.poll(()=>!!main).toBe(true);
      const first=main;
      answer(first,tool('local_analyze',{question:'Count retries',path:'build.log'}));
      await expect.poll(()=>!!local).toBe(true);
      await expect(panel).toContainText('В работе');
      answer(local,'One retry');
      await expect(panel).toContainText('Запросов 1 · вход 137 · выход 12');
      await expect(panel).toContainText('Готов к следующему запросу');
      await expect.poll(()=>main!==first).toBe(true);
      finish=true;answer(main,'Наблюдение закончено');
      await expect(page.locator('.feed')).toContainText('Наблюдение закончено',{timeout:15000});
      await ready();
    },{script:true,helperUrl});
  });
});

test('split work watches locally, exposes only the summary, persists for this project and switches off',async({page},info)=>{
  test.setTimeout(80000);
  const local=[],primary=[];
  let path,write;
  await withHelper((body,res)=>{local.push(body);answer(res,'Only one retry.')},async helperUrl=>{
    const main=(messages,res,tools)=>{
      primary.push(JSON.stringify(messages));
      if(messages.at(-1).role==='tool')return answer(res,'Наблюдение закончено');
      if(!tools?.some(t=>t.function.name==='local_analyze'))return answer(res,'Без помощника');
      if(!write)write=setTimeout(()=>appendFileSync(path,'COMPLETE\n'),900);
      return tool('local_analyze',{question:'Count retries',path:'build.log',until_line:'COMPLETE',wait_seconds:7});
    };
    await page.setViewportSize({width:390,height:844});
    await withLocalModel(page,info,main,async({cwd,home,ready})=>{
      path=resolve(cwd,'build.log');
      writeFileSync(path,'INCOMPLETE\nonly-in-local-file: retry\n');
      await choose(page,true);await ready();
      await ask(page,'Проверь завершение сборки','Наблюдение закончено');
      expect(local).toHaveLength(1);
      expect(local[0].tools??[]).toHaveLength(0);
      expect(JSON.stringify(local)).toContain('only-in-local-file');
      expect(primary).toHaveLength(2);
      expect(primary[1]).toContain('Only one retry.');
      expect(primary[1]).toContain('Exact line observed');
      expect(primary.join('')).not.toContain('only-in-local-file');
      expect(usage(home).map(r=>r.model)).toEqual(['main','helper','main']);
      await expect(page.locator('.feed')).toContainText('Локальный помощник helper · запросов 1 · вход 137');
    },{script:true,helperUrl});
    await withLocalModel(page,info,main,async({ready})=>{
      await choose(page,false);await ready();
      await ask(page,'Проверка отключения','Без помощника');
      expect(local).toHaveLength(1);
    },{script:true,helperUrl,trusted:true});
  });
});

test('UI remembers an explicit primary per folder and does not fall back to cloud on a profile change',async({page},info)=>{
  const picker=page.getByTitle('Выбрать модель',{exact:true});
  let local=0,cloud=0;
  const main=(_,res)=>{cloud++;answer(res,'cloud')};
  await withHelper((_,res)=>{local++;answer(res,'Ответ локальной модели')},async helperUrl=>{
    await withLocalModel(page,info,main,async({ready})=>{
      await picker.click();
      await page.getByRole('button',{name:'Выбрать helper',exact:true}).click();
      await expect(picker).toHaveText('helper');
      await ready();
    },{script:true,helperUrl});
    await withLocalModel(page,info,main,async()=>{
      await expect(picker).toHaveText('helper');
      await ask(page,'Продолжай','Ответ локальной модели');
      expect(local).toBe(1);
    },{script:true,helperUrl,trusted:true});
    await withLocalModel(page,info,main,async()=>{
      await expect(picker).toHaveText('main');
    },{script:true,helperUrl,cwd:info.outputPath('secondFolder')});
    await withHelper((_,res)=>res.end(),async changed=>{
      await withLocalModel(page,info,main,async()=>{
        await expect(picker).not.toHaveText(/main|helper/);
        expect(cloud).toBe(0);
      },{script:true,helperUrl:changed,trusted:true});
    });
  });
});

test('split work keeps the accepted plan on a renamed step, corrects it, and shows the reason for incomplete work',async({page},info)=>{
  const names=['Inspect inventory','Check versions','Check routes','Verify restore','Check copies','Apply change','Verify health'];
  let turns=0,feedback='',review='',followup=[];
  const plan=(done,change=false)=>tool('plan_update',{items:names.map((step,i)=>({
    step:i===0&&change?step+' (missing receipt)':step,
    status:done.includes(i)?'completed':'pending'
  }))},'plan'+turns);
  const main=(messages,res)=>{
    turns++;
    if(turns===1)return plan([1,2]);
    if(turns===2)return plan([1,2,3,4],true);
    if(turns===3){
      feedback=JSON.stringify(messages.at(-1));
      return plan([1,2,3,4]);
    }
    if(turns===4)return tool('report_progress',{done:'Verified copies',blocked:'Missing backup target',next:'Choose storage'},'progress');
    if(turns===6)review=JSON.stringify(messages);
    if(turns===7){
      followup=messages;
      return answer(res,'Выбран отдельный диск');
    }
    // Include the plan and tool schemas in the simulated input usage.
    return answer(res,'Проверки выполнены. Где сохранить резервную копию?',3600);
  };
  await withHelper((_,res)=>res.end(),async helperUrl=>{
    await withLocalModel(page,info,main,async({ready,home})=>{
      await choose(page,true);await ready();
      await ask(page,'Проверь готовность','Где сохранить резервную копию?');
      expect(feedback).toContain('Plan unchanged');
      expect(feedback).toContain('Inspect inventory');
      expect(review).toContain('Keep the affected operation on hold');
      expect(turns).toBe(6);
      const feed=page.locator('.feed');
      await expect(feed).toContainText('3 из 7');
      await expect(feed).toContainText('Осталось по плану');
      await expect(feed).toContainText('Локальный помощник helper · запросов 0');
      await expect(feed).not.toContainText('исчезли');
      const root=resolve(home,'projects');
      const db=new DatabaseSync(resolve(root,readdirSync(root)[0],'journal.db'),{readOnly:true});
      try{
        const plans=db.prepare("select payload from events where kind='plan.updated' order by seq").all();
        expect(plans.map(r=>JSON.parse(r.payload).completed)).toEqual([2,4]);
        expect(db.prepare('select status from runs').get().status).toBe('blocked');
      }finally{db.close()}
      await ask(page,'/evidence',/Причина остановки · Модель сообщила после повторной проверки #\d+ · Missing backup target/);
      await ask(page,'На отдельный диск','Выбран отдельный диск');
      expect(followup.some(m=>m.role==='user'&&m.content.includes('Проверь готовность'))).toBe(true);
      expect(followup.some(m=>m.role==='assistant'&&m.content.includes('Где сохранить резервную копию?'))).toBe(true);
      expect(followup.some(m=>m.role==='tool'||m.tool_calls?.length)).toBe(false);
    },{script:true,helperUrl});
  });
});

test('split team runs two readers concurrently on separate queues even with one local slot',async({page},info)=>{
  let parallel=false,waiting,serial=0;
  const seen=[];
  function reader(local,messages,res,tools){
    const text=JSON.stringify(messages);
    const focus=text.includes('Investigate the first question')?1:text.includes('Investigate the second question')?2:0;
    seen.push({local,focus,tools:tools?.map(t=>t.function.name)});
    if(!focus)return answer(res,'Ответ собран');
    if(messages.at(-1).role==='tool')return answer(res,tool('finish',{status:'done',result:'peer-'+focus,evidence:['original-'+focus],open_issues:[]},'last'+focus));
    const reply=()=>answer(res,tool('read',{path:focus+'.txt'},'read'+focus));
    if(!waiting){
      waiting=reply;
      serial=setTimeout(()=>{waiting=null;reply()},5000);
    }else{
      clearTimeout(serial);parallel=true;waiting();reply();
    }
  }
  await withHelper((body,res)=>reader(true,body.messages,res,body.tools),helperUrl=>
    withLocalModel(page,info,(m,r,t)=>{reader(false,m,r,t)},async({cwd,home,ready})=>{
      for(const i of [1,2])writeFileSync(resolve(cwd,i+'.txt'),'original-'+i);
      await choose(page,true);await ready();
      await ask(page,'/team Прочитай 1.txt | Прочитай 2.txt','Ответ собран');
      expect(parallel).toBe(true);
      expect(seen.filter(x=>x.local).map(x=>x.focus)).toEqual([2,2]);
      expect(seen.filter(x=>!x.local).map(x=>x.focus)).toEqual([1,1,0]);
      for(const r of seen)expect(r.tools.filter(n=>!['finish','read','glob','search','request_grant'].includes(n))).toEqual([]);
      expect(usage(home).filter(r=>r.model==='helper')).toHaveLength(2);
    },{helperUrl,script:true}));
});

test('split work stays on the main model if the selected helper is down',async({page},info)=>{
  let visible;
  await withHelper((b,res)=>res.writeHead(503).end(),(helperUrl,stop)=>
    withLocalModel(page,info,(m,r,t)=>{
      visible=t?.some(tool=>tool.function.name==='local_analyze');
      answer(r,'Готово без помощника');
    },async({ready})=>{
      await choose(page,true);await ready();
      stop();
      await ask(page,'Проверка доступности','Готово без помощника');
      expect(visible).toBe(false);
      await expect(page.locator('.feed')).toContainText('Локальный помощник helper недоступен');
    },{script:true,helperUrl}));
});

test('a watch timeout returns unknown without inferring completion or sending the log',async({page},info)=>{
  const primary=[];
  let localCalls=0;
  await withHelper((_,res)=>{localCalls++;answer(res,'Unexpected inference')},helperUrl=>
    withLocalModel(page,info,(m,res)=>{
      primary.push(JSON.stringify(m));
      if(m.at(-1).role==='tool')return answer(res,'Статус неизвестен');
      return tool('local_analyze',{question:'Check progress',path:'partial.log',until_line:'DONE',wait_seconds:1});
    },async({cwd,ready})=>{
      writeFileSync(resolve(cwd,'partial.log'),'local-row\nNOT DONE\nDONE');
      await choose(page,true);await ready();
      await ask(page,'Проверить отметку','Статус неизвестен');
      expect(primary).toHaveLength(2);
      expect(primary[1]).toContain('Process status unknown');
      expect(primary[1]).not.toContain('local-row');
      expect(localCalls).toBe(0);
    },{helperUrl,script:true}));
});

test('revoking trust clears helper selection even after trusting the project again',async({page},info)=>{
  const reject=(_,res)=>res.writeHead(500).end();
  await withHelper(reject,helperUrl=>withLocalModel(page,info,reject,async({ready})=>{
    await choose(page,true);await ready();
    for(const action of ['/untrust','/trust']){
      await page.getByLabel('Задача',{exact:true}).fill(action);
      await page.getByLabel('Отправить',{exact:true}).click();
      await page.getByText('Да (y)').click();
      await ready();
    }
    await page.getByTitle('Выбрать модель',{exact:true}).click();
    await expect(page.getByRole('button',{name:'Сделать помощником'})).toHaveAttribute('aria-pressed','false');
    await page.keyboard.press('Escape');
  },{helperUrl,script:true}));
});

for(const changed of [false,true])test('schedule with a cloud primary '+(changed?'rejects a changed helper':'binds to the local helper'),async({page},info)=>{
  let calls=0;
  const local=[];
  const reject=(_,res)=>{calls++;res.writeHead(500).end()};
  await withHelper((body,res)=>{local.push(body);answer(res,'Local status checked')},helperUrl=>withLocalModel(page,info,reject,async({home,ready})=>{
    await choose(page,true);await ready();
    await page.getByLabel('Задача',{exact:true}).fill('/schedule add');
    await page.getByLabel('Отправить',{exact:true}).click();
    for(const text of ['every 3600','UTC','Check the last status in build.log']){
      await page.locator('#answer').fill(text);
      await page.getByText('Ответить',{exact:true}).click();
    }
    if(changed){
      const file=resolve(home,'config.toml');
      const next=helperUrl.endsWith(':8081')?'http://127.0.0.1:8082':'http://127.0.0.1:8081';
      writeFileSync(file,readFileSync(file,'utf8').replace(helperUrl,next));
    }
    await page.getByText('Нет (N)').click();
    if(changed){
      await expect(page.locator('.feed')).toContainText('Локальный помощник изменился');
      await ready();
      expect(calls).toBe(0);
      expect(local).toHaveLength(0);
      return;
    }
    await expect(page.locator('.answer')).toContainText('Разрешить запуски');
    await page.getByText('Да (y)').click();
    await expect(page.locator('.feed')).toContainText('Задание 1 добавлено');
    await ready();
    await choose(page,false);await ready();
    const dir=resolve(home,'projects');
    const db=new DatabaseSync(resolve(dir,readdirSync(dir)[0],'schedule.db'));
    try{
      const job=JSON.parse(db.prepare("SELECT body FROM jobs WHERE state='active'").get().body);
      expect(job.mandate.model).toBe('helper');
      db.exec('UPDATE jobs SET due=unixepoch()-5 WHERE id=1');
      await page.getByLabel('Задача',{exact:true}).fill('/schedule due 1');
      await page.getByLabel('Отправить',{exact:true}).click();
      await page.getByText('Да (y)').click();
      await expect(page.locator('.feed')).toContainText('Задание 1 · done',{timeout:15000});
      await ready();
      expect(local).toHaveLength(1);
      expect(JSON.stringify(local[0].messages)).toContain('Check the last status in build.log');
      expect(local[0].tools.some(t=>t.function.name==='local_analyze')).toBe(false);
      expect(calls).toBe(0);
    }finally{db.close()}
  },{helperUrl,script:true}));
});

// Opt in only with a running local llama.cpp server. Both main-model turns
// go to the fixture. Count the actual prompts, including helper tool schemas.
test('Muse compares main input with and without a local log summary',async({page},info)=>{
  const helperUrl=process.env.BFG_TEST_SPLIT_LLAMA;
  test.skip(!helperUrl);
  test.setTimeout(220000);
  expect(helperUrl).toMatch(/^http:\/\/127\.0\.0\.1:\d+$/);
  async function post(path,body){
    const res=await fetch(helperUrl+path,{method:'POST',redirect:'error',headers:{'content-type':'application/json'},body:JSON.stringify(body)});
    expect(res.ok,path).toBe(true);
    return res.json();
  }
  async function count({messages,tools}){
    const {prompt}=await post('/apply-template',{messages,tools,add_generation_prompt:true});
    expect(prompt.length).toBeGreaterThan(0);
    return (await post('/tokenize',{content:prompt,add_special:false,parse_special:true})).tokens.length;
  }
  for(const rows of [12,180,450]){
    const log=Array.from({length:rows},(_,i)=>'job '+(i+1)+(i===Math.floor(rows/2)?' FAILED E_TIMEOUT':' completed OK duration '+(i+10)+'ms')).join('\n');
    const question='Which job failed in report.txt? Give only the job number and the exact error code.';
    const results=[];
    for(const enabled of [false,true]){
      const requests=[];
      await withLocalModel(page,info,(m,res,t,choice,body)=>{
        requests.push(body);
        if(m.at(-1).role==='tool')return answer(res,'Сравнение завершено');
        return t.some(x=>x.function.name==='local_analyze')?tool('local_analyze',{question,path:'report.txt'}):tool('read',{path:'report.txt'});
      },async({cwd,home,ready})=>{
        writeFileSync(resolve(cwd,'report.txt'),log);
        if(enabled){await choose(page,true);await ready()}
        await ask(page,question,'Сравнение завершено');
        expect(requests).toHaveLength(2);
        const result=requests[1].messages.at(-1).content;
        expect(result).toContain('E_TIMEOUT');
        const job=Math.floor(rows/2)+1;
        if(enabled)expect(result).toMatch(new RegExp('\\b'+job+'\\b'));
        else expect(result).toContain('job '+job+' FAILED E_TIMEOUT');
        expect(result.includes('completed OK duration')).toBe(!enabled);
        const helper=usage(home).filter(r=>r.model==='helper');
        expect(helper).toHaveLength(Number(enabled));
        const tokens=await Promise.all(requests.map(count));
        results.push({enabled,tokens,total:tokens[0]+tokens[1],helper});
      },{helperUrl,script:true,home:info.outputPath('profile-'+rows+'-'+enabled)});
    }
    console.log('Split input comparison',JSON.stringify({rows,results}));
    if(rows>=180)expect(results[1].total).toBeLessThan(results[0].total);
  }
});

for(const upgrade of [false,true])test('repository metadata reaches the cloud intact '+(upgrade?'after a 0.0.12 privacy pause':'on a new task'),async({page},info)=>{
  test.skip(upgrade&&!process.env.BFG_TEST_BEFORE_PII_REMOVAL,'Supply 0.0.12 to test old pause recovery');
  test.setTimeout(55000);
  const sent=[], current=process.env.BFG_TEST_BIN;
  const entry={full_name:'group/project',ssh_url:'git@host.invalid:group/project.git',id:'1234567890123456'};
  const top=(messages,res)=>{
    sent.push(messages);
    if(sent.length===1)return tool('read',{path:'repos.json'},'read-repos');
    answer(res,'Repository data received');
  };
  const finish=async ready=>{
    await expect(page.locator('.feed')).toContainText('Repository data received',{timeout:15000});
    await ready();
    expect(sent).toHaveLength(2);
    const receipt=sent[1].find(m=>m.role==='tool'&&m.tool_call_id==='read-repos');
    for(const value of Object.values(entry))expect(receipt.content).toContain(value);
  };
  await withHelper((_,res)=>answer(res,'unexpected'),async helperUrl=>{
    try{
      if(upgrade)process.env.BFG_TEST_BIN=process.env.BFG_TEST_BEFORE_PII_REMOVAL;
      await withLocalModel(page,info,top,async({cwd,ready})=>{
        writeFileSync(resolve(cwd,'repos.json'),JSON.stringify([entry]));
        await choose(page,true);await ready();
        await ask(page,'Прочитай список проектов из repos.json',upgrade?'Пауза (privacy)':'Repository data received');
        if(!upgrade)return finish(ready);
        expect(sent).toHaveLength(1);
      },{helperUrl,script:true});
    }finally{
      if(current)process.env.BFG_TEST_BIN=current;
      else delete process.env.BFG_TEST_BIN;
    }
    if(upgrade)await withLocalModel(page,info,top,async({ready})=>{
      await page.getByLabel('Задача',{exact:true}).fill('/resume');
      await page.getByLabel('Отправить',{exact:true}).click();
      const row=page.locator('.choices details');
      await row.locator('summary').click();
      await row.getByRole('button',{name:/Продолжить/}).click();
      await finish(ready);
    },{helperUrl,script:true,trusted:true});
  });
});

// Guard against stopping a cloud task on every /resume of the same read.
// The helper being available must neither run it nor change the privacy check.
for (const helper of [false,true]) for (const upgrade of [false,true]) {
  for (const kind of ['generator','unknown','literal']) {
    test('cloud read '+kind+' helper='+helper+' upgrade='+upgrade,async({page},info)=>{
      const previous=process.env.BFG_TEST_READ_PREVIOUS;
      test.skip(upgrade&&!previous,'Supply 0.0.35 to exercise a privacy-paused read');
      test.setTimeout(80000);
      const marker=['sensitive','local','fixture'].join('-');
      const source={
        generator:'password = secrets.token_urlsafe(32)',
        unknown:'password = issue_random_value()',
        literal:['password',' = "',marker,'"'].join('')
      }[kind];
      const sent=[], current=process.env.BFG_TEST_BIN;
      let local=0;
      const top=(messages,res,tools)=>{
        sent.push({messages,tools});
        if(sent.length===1)return tool('read',{path:'source.py'},'inspect-code');
        if(sent.length===2)return tool('read',{path:'another.py'},'inspect-other');
        answer(res,'Continue verified');
      };
      const finish=async({home,ready})=>{
        await expect(page.locator('.feed')).toContainText('Continue verified',{timeout:15000});
        await ready();
        expect(sent).toHaveLength(3);
        const tools=sent[2].messages.filter(m=>m.role==='tool');
        const seen=tools.find(m=>m.tool_call_id==='inspect-code');
        expect(seen.content).toContain(kind==='generator'?source:'withheld locally');
        expect(tools.find(m=>m.tool_call_id==='inspect-other').content).toContain('SAFE_FOLLOWUP');
        expect(JSON.stringify(sent)).not.toContain(marker);
        expect(sent[0].tools.some(t=>t.function.name==='local_analyze')).toBe(helper);
        expect(local).toBe(0);
        const dir=resolve(home,'projects');
        const db=new DatabaseSync(resolve(dir,readdirSync(dir)[0],'journal.db'),{readOnly:true});
        try{
          const tally=db.prepare("SELECT (SELECT count(*) FROM runs WHERE parent_id IS NULL) roots, (SELECT count(*) FROM events WHERE kind='tool.started' AND json_extract(payload,'$.name')='read') reads").get();
          expect(tally).toEqual({roots:1,reads:2});
        }finally{db.close()}
      };
      await withHelper((_,res)=>{local++;answer(res,'unexpected')},async helperUrl=>{
        try{
          if(upgrade)process.env.BFG_TEST_BIN=previous;
          await withLocalModel(page,info,top,async ctx=>{
            writeFileSync(resolve(ctx.cwd,'source.py'),source+'\n');
            writeFileSync(resolve(ctx.cwd,'another.py'),'# SAFE_FOLLOWUP\n');
            if(helper){await choose(page,true);await ctx.ready()}
            await ask(page,'Проверь исходный код source.py и another.py',upgrade?'Пауза (privacy)':'Continue verified');
            if(!upgrade)return finish(ctx);
            expect(sent).toHaveLength(1);
          },{helperUrl,script:true});
        }finally{
          if(current)process.env.BFG_TEST_BIN=current;
          else delete process.env.BFG_TEST_BIN;
        }
        if(upgrade)await withLocalModel(page,info,top,async ctx=>{
          await page.getByLabel('Задача',{exact:true}).fill('/resume');
          await page.getByLabel('Отправить',{exact:true}).click();
          const row=page.locator('.choices details');
          await row.locator('summary').click();
          await row.getByRole('button',{name:/Продолжить/}).click();
          await finish(ctx);
        },{helperUrl,script:true,trusted:true});
      });
    });
  }
}
