import {test, expect} from '@playwright/test';
import {execFile,spawn,spawnSync} from 'node:child_process';
import {promisify} from 'node:util';
import {createInterface} from 'node:readline';
import {mkdirSync, readdirSync, copyFileSync, statSync, existsSync, symlinkSync, unlinkSync} from 'node:fs';
import {DatabaseSync} from 'node:sqlite';
import {once} from 'node:events';
import {resolve} from 'node:path';
import {withLocalModel} from './test-model.js';

const bin=process.env.BFG_TEST_BIN||'bfg';

test('a legacy schedule requires a new approval in its folder and follows no linked lock',async({},info)=>{
  const cwd=info.outputPath('current'),home=info.outputPath('profile');
  mkdirSync(cwd,{recursive:true});
  const env={...process.env,ZA_LANG:'ru', ZA_HOME:home,LLAMA_URL:'http://127.0.0.1:1'};
  delete env.ZAM_TOKEN;
  delete env.ZA_MEMORY_TOKEN;
  function run(args,input='',ok=true){
    const r=spawnSync(bin,args,{cwd,env,input,windowsHide:true,encoding:'utf8',timeout:8000});
    expect(r.status,r.stderr).toBe(ok?0:1);
    return r.stderr;
  }
  run(['trust','--project','.']);
  run(['schedule','add','--every','3600','Review'],'y\n');
  const roots=resolve(home,'projects');
  const [id]=readdirSync(roots);
  const db=resolve(roots,id,'schedule.db');
  function state(change=false){
    const sql=new DatabaseSync(db);
    try {
      if(change)sql.exec("UPDATE jobs SET body=json_remove(body,'$.mandate.project_id'),due=unixepoch()");
      return sql.prepare("SELECT state,json_extract(body,'$.mandate.project_id') as project FROM jobs").get();
    } finally {sql.close();}
  }
  expect(state()).toMatchObject({state:'active',project:id});
  state(true);
  expect(run(['schedule','tick'])).toContain('approval-required');
  const resume=['schedule','resume','1'];
  expect(run(resume,'\n')).toContain('[y/N]');
  expect(state()).toMatchObject({state:'paused',project:null});
  expect(run(resume,'y\n')).toContain('возобновлено');
  expect(state()).toMatchObject({state:'active',project:id});
  const lock=resolve(roots,id,'schedule.lock');
  unlinkSync(lock);
  symlinkSync(cwd,lock,process.platform==='win32'?'junction':'dir');
  try{
    expect(run(['schedule','tick'],'',false)).toContain('путь расписания');
  }finally{unlinkSync(lock);}
});

test('a project never executes another project schedule even if trust and configuration match',async({page},info)=>{
  test.setTimeout(30000);
  let calls=0;
  await withLocalModel(page,info,(_,response)=>{
    calls++;
    response.writeHead(400);
    response.end();
  },async({endpointUrl})=>{
    const ctx=setup(info,endpointUrl);
    const [,one,two,three]=ctx.projects;
    await ctx.due(1);
    const roots=resolve(ctx.env.ZA_HOME,'projects');
    const files=readdirSync(roots).map(id=>resolve(roots,id,'schedule.db'));
    const [source]=files.filter(p=>existsSync(p)&&statSync(p).isFile());
    const [copy,legacy]=files.filter(p=>!existsSync(p));
    for (const other of [copy,legacy])copyFileSync(source,other);
    const sqlite=new DatabaseSync(legacy);
    try {
      sqlite.exec("UPDATE jobs SET body=json_remove(body,'$.mandate.project_id')");
    } finally {sqlite.close();}
    const out=[];
    for (const cwd of [two,three]){
      const {stderr}=await promisify(execFile)(bin,['schedule','tick'],{cwd,env:ctx.env,timeout:14000,windowsHide:true});
      out.push(stderr);
    }
    expect(calls).toBe(0);
    expect(out.filter(o=>o.includes('wrong-project'))).toHaveLength(1);
    expect(out.filter(o=>o.includes('approval-required'))).toHaveLength(1);
    for (const dir of [two,three]){
      expect(ctx.cli(dir,['schedule','list'])).toContain('paused');
      expect(ctx.cli(dir,['schedule','history'])).toContain('run —');
    }
    expect(ctx.cli(one,['schedule','history'])).toContain('История запусков пуста');
  },{script:true});
});


function setup(info,endpointUrl){
  const home=info.outputPath('daemon-home');
  const env={...process.env,ZA_LANG:'ru',ZA_HOME:home,LLAMA_URL:endpointUrl};
  delete env.ZAM_TOKEN;
  delete env.ZA_MEMORY_TOKEN;
  const projects=['bad','one','two','excluded'].map(name=>info.outputPath(name));
  const [cwd]=projects;
  const cli=(dir,args,input='')=>{
    const cmd=spawnSync(bin,args,{cwd:dir,env,input,encoding:'utf8',timeout:12000,windowsHide:true});
    expect(cmd.status,cmd.stderr).toBe(0);
    return cmd.stderr+cmd.stdout;
  };
  for(const [i,dir] of projects.entries()){
    mkdirSync(dir,{recursive:true});
    cli(dir,['trust','--project','.']);
    if(!i){
      const db=resolve(home,'projects');
      const [id]=readdirSync(db);
      mkdirSync(resolve(db,id,'schedule.db'));
    }
  }
  async function due(count){
    // Each CLI invocation needs its own future date. Provisioning one project
    // must not use up the scheduling window of another.
    let at;
    for(let i=1;i<=count;i++){
      at=new Date(Date.now()+3000);
      cli(projects[i],['schedule','add','--at',at.toISOString(),'JOB_'+i],'y\n');
    }
    await new Promise(done=>setTimeout(done,Math.max(1,at-Date.now()+30)));
  }
  return {env,projects,cli,due};
}

async function connect(page,ctx,task) {
  const {projects,env}=ctx;
  const args=['daemon',...projects.slice(0,3).flatMap(dir=>['--project',dir]),'--project','.'];
  const proc=spawn(bin,args,{env,cwd:projects[1],windowsHide:true});
  const exit=once(proc,'exit');
  let output='';
  proc.stderr.on('data',data=>{output+=data});
  proc.stdout.on('data',data=>{output+=data});
  const reader=createInterface({input:proc.stdout})[Symbol.asyncIterator]();
  try{
    const url=new URL((await reader.next()).value);
    const pin=(await reader.next()).value.match(/\d{8}/)[0];
    const api=url.origin+'/api/daemon';
    expect((await fetch(api)).status).toBe(401);
    for (const origin of ['null','https://example.invalid']){
      const rejected=await fetch(api,{headers:{origin}});
      expect(rejected.status).toBe(403);
      expect(rejected.headers.get('access-control-allow-origin')).toBeNull();
      expect(rejected.headers.get('cache-control')).toBe('no-store');
    }
    await page.setViewportSize({width:390,height:844});
    await page.addInitScript(() => window === window.top && localStorage.setItem('zero.appearance.v1', JSON.stringify({language:'ru'})));
    await page.goto(url.href);
    await page.getByLabel('Одноразовый код').fill(pin);
    await page.getByText('Подключиться →').click();
    const ready=async()=>expect(page.locator('.badge')).toHaveText('Готов к работе');
    await ready();
    const cookieOnly=await page.evaluate(async()=> (await fetch('/api/daemon')).status);
    expect(cookieOnly).toBe(401);
    const state=()=>page.evaluate(async()=>{
      const res=await fetch('/api/daemon',{headers:{'X-ZeroAgent':sessionStorage.getItem('zeroagent')}});
      if(!res.ok)throw Error('daemon state unavailable');
      return res.json();
    });
    const send=async text=>{
      await page.getByLabel('Задача',{exact:true}).fill(text);
      await page.getByLabel('Отправить',{exact:true}).click();
    };
    await task({state,send,ready});
    await send('/exit');
    expect((await exit)[0]).toBe(0);
    expect(/JOB_|SCHEDULE_RESULT/.test(output)).toBe(false);
  }finally{
    if(proc.exitCode===null && proc.signalCode===null)proc.kill();
    await exit;
  }
}

test('daemon isolates schedules, continues after a damaged database and catches up exactly once',async({page,context},info)=>{
  test.setTimeout(50000);
  const calls=[];
  await withLocalModel(page,info,(messages,res)=>{
    calls.push(JSON.stringify(messages).match(/JOB_\d/g));
    res.writeHead(200,{'Content-Type':'text/event-stream'});
    res.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta:{role:'assistant',content:'SCHEDULE_RESULT'},finish_reason:null}]})+'\n\n');
    res.end('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta:{},finish_reason:'stop'}],
      usage:{prompt_tokens:130,completion_tokens:10,total_tokens:140}})+'\n\ndata: [DONE]\n\n');
  },async({endpointUrl})=>{
    const ctx=setup(info,endpointUrl);
    const [,one,two,excluded]=ctx.projects;
    await ctx.due(3);
    const tab=await context.newPage();
    for(let i=0;i<2;i++){
      await connect(tab,ctx,async({state,send,ready})=>{
        await expect.poll(async()=> (await state()).rounds,{timeout:16000}).toBeGreaterThan(0);
        const snapshot=await state();
        expect(snapshot.projects.map(x=>x.state)).toEqual(['error','idle','idle']);
        expect(JSON.stringify(snapshot)).not.toContain('JOB_');
        expect(JSON.stringify(snapshot)).not.toContain('daemon-home');
        await send('/schedule status');
        await expect(tab.locator('.stream')).toContainText('Проектов в обслуживании · 3');
        await expect(tab.locator('.stream')).toContainText('Ошибка расписания');
        await ready();
        await tab.reload();
        await ready();
        expect((await state()).projects).toHaveLength(3);
        expect(await tab.evaluate(()=>document.documentElement.scrollWidth)).toBeLessThanOrEqual(390);
      });
    }
    expect(calls).toEqual([['JOB_1'],['JOB_2']]);
    for(const dir of [one,two]){
      const history=ctx.cli(dir,['schedule','history']);
      expect(history.match(/done/g)).toHaveLength(1);
      expect(history).toContain('токенов 140');
    }
    expect(ctx.cli(excluded,['schedule','history'])).toContain('История запусков пуста');
  },{script:true});
});

test('daemon shutdown pauses a running job without claiming another project',async({page,context},info)=>{
  test.setTimeout(40000);
  let calls=0;
  await withLocalModel(page,info,(_,response)=>{
    calls++;
    response.writeHead(200,{'Content-Type':'text/event-stream'});
    response.write(': waiting for stop\n\n');
  },async({endpointUrl})=>{
    const ctx=setup(info,endpointUrl);
    const [,one,two]=ctx.projects;
    await ctx.due(2);
    const tab=await context.newPage();
    await connect(tab,ctx,async({state})=>{
      await expect.poll(()=>calls,{timeout:10000}).toBe(1);
      expect((await state()).projects.map(x=>x.state)).toEqual(['error','checking','pending']);
      expect(ctx.cli(one,['schedule','tick'])).toContain('другим процессом');
    });
    expect(ctx.cli(one,['schedule','history'])).toMatch(/paused|interrupted/);
    expect(ctx.cli(two,['schedule','history'])).toContain('История запусков пуста');
    expect(calls).toBe(1);
  },{script:true});
});

test('headless daemon services the current folder without printing a login code or job content',async({page},info)=>{
  test.setTimeout(30000);
  let calls=0;
  await withLocalModel(page,info,(_,response)=>{
    calls++;
    response.writeHead(200,{'Content-Type':'text/event-stream'});
    response.end('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta:{role:'assistant',content:'SCHEDULE_RESULT'},finish_reason:'stop'}],
      usage:{prompt_tokens:130,completion_tokens:10,total_tokens:140}})+'\n\ndata: [DONE]\n\n');
  },async({endpointUrl})=>{
    const ctx=setup(info,endpointUrl);
    const [,one,two]=ctx.projects;
    await ctx.due(2);
    const proc=spawn(bin,['daemon','--headless'],{cwd:one,env:ctx.env,windowsHide:true});
    const exit=once(proc,'exit');
    let output='';
    proc.stderr.on('data',data=>{output+=data});
    proc.stdout.on('data',data=>{output+=data});
    try {
      await expect.poll(()=>ctx.cli(one,['schedule','history']).includes('done'),{timeout:10000}).toBe(true);
      expect(ctx.cli(two,['schedule','history'])).toContain('История запусков пуста');
      expect(calls).toBe(1);
    } finally {
      if(proc.exitCode===null && proc.signalCode===null)proc.kill();
      await exit;
    }
    expect(/JOB_|SCHEDULE_RESULT|http:|Код входа|Sign-in code/.test(output)).toBe(false);
  },{script:true});
});
