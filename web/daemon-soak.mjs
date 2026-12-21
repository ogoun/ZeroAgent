// Run with BFG_TEST_BIN set to the absolute path of a release binary.
// Each run owns a new ignored profile, two repeating schedules and a loopback fixture.
import assert from 'node:assert/strict';
import {spawn,spawnSync} from 'node:child_process';
import {once} from 'node:events';
import {createHash} from 'node:crypto';
import {mkdirSync,mkdtempSync,readFileSync} from 'node:fs';
import {createServer} from 'node:http';
import {isAbsolute,resolve} from 'node:path';
import {setTimeout as delay} from 'node:timers/promises';
import {pair,rss,stop} from './daemon-client.mjs';

const bin=process.env.BFG_TEST_BIN;
assert.ok(bin && isAbsolute(bin),'set BFG_TEST_BIN');
const sha256=createHash('sha256').update(readFileSync(bin)).digest('hex');
const parent=resolve(import.meta.dirname,'../.tmp');
mkdirSync(parent,{recursive:true});
const dir=mkdtempSync(resolve(parent,'daemon-soak-'));
const dirs=Array.from({length:32},(_,i)=>resolve(dir,'project-'+i));
const jobs=new Map([['periodic-job-0',0],['periodic-job-31',0]]);
let leaks=0;
const fixture=createServer(async(req,res)=>{
  res.setHeader('content-type','application/json');
  if(req.url==='/props')return res.end(JSON.stringify({default_generation_settings:{n_ctx:32768},
    total_slots:1,model_path:'/models/Qwen3.8-27B-Q4_K_M.gguf',build_info:'b7100-abc'}));
  if(req.url==='/v1/models')return res.end(JSON.stringify({data:[{id:'fixture',context_length:32768}]}));
  let body='';
  for await(const part of req) body+=part;
  if(req.url==='/apply-template')return res.end(JSON.stringify({prompt:'fixture'}));
  if(req.url.startsWith('/slots/'))return res.end('{}');
  if(req.url!=='/v1/chat/completions'){res.writeHead(404);return res.end();}
  const tags=new Set(JSON.stringify(JSON.parse(body).messages).match(/periodic-job-\d+/g));
  const [tag]=tags;
  if(tags.size!==1 || !jobs.has(tag)){
    leaks++;
    res.writeHead(400);
    return res.end();
  }
  jobs.set(tag,jobs.get(tag)+1);
  res.writeHead(200,{'content-type':'text/event-stream'});
  const send=(delta,finish_reason,usage)=>res.write('data: '+JSON.stringify({
    model:'fixture',choices:[{index:0,delta,finish_reason}],usage})+'\n\n');
  send({role:'assistant',content:'Done'},null);
  await delay(400);
  send({},'stop',{prompt_tokens:130,completion_tokens:10,total_tokens:140});
  res.end('data: [DONE]\n\n');
});

async function run(){
  const env={...process.env, ZA_HOME:resolve(dir,'profile'),LLAMA_URL:'http://127.0.0.1:'+fixture.address().port};
  delete env.ZAM_TOKEN;
  delete env.ZA_MEMORY_TOKEN;
  const cli=(cwd,args,input='')=>{
    const cmd=spawnSync(bin,args,{cwd,env,input,windowsHide:true,encoding:'utf8',timeout:10000});
    assert.equal(cmd.status,0,args.slice(0,2).join(' '));
    return cmd.stderr+cmd.stdout;
  };
  for(const cwd of dirs){
    mkdirSync(cwd);
    cli(cwd,['schedule','list']);
  }
  // Start the two timers after provisioning, which can take longer than a poll.
  for(const [i,cwd] of dirs.entries()){
    if(jobs.has('periodic-job-'+i)){
      cli(cwd,['trust','--project','.']);
      cli(cwd,['schedule','add','--every','60','periodic-job-'+i],'y\n');
      assert.match(cli(cwd,['schedule','list']),/active/);
    }
  }
  const start=performance.now();
  const elapsed=()=>Math.round(performance.now()-start);
  const daemon=spawn(bin,['daemon',...dirs.flatMap(p=>['--project',p])],{cwd:dirs[0],env,windowsHide:true});
  const exit=once(daemon,'exit');
  const watchdog=setTimeout(()=>daemon.kill(),250000);
  daemon.stderr.resume();
  const rssBytes=[],latency=[],seen=new Set();
  let startupMs,rounds=0,next=0;
  try{
    const {origin,headers}=await pair(daemon);
    while(true){
      const t=performance.now();
      const res=await fetch(origin+'/api/daemon',{headers,signal:AbortSignal.timeout(4000)});
      assert.equal(res.status,200);
      const state=await res.json();
      latency.push(performance.now()-t);
      assert.equal(state.projects.length,dirs.length);
      assert.ok(state.rounds>=rounds);
      rounds=state.rounds;
      let idle=true;
      for(const {id,state:phase} of state.projects){
        assert.ok(['checking','idle','pending'].includes(phase),phase);
        if(phase==='checking')seen.add(id);
        if(phase!=='idle')idle=false;
      }
      if(rounds && idle)startupMs??=elapsed();
      if(startupMs && elapsed()>=next){
        next=elapsed()+10000;
        rssBytes.push(rss(daemon.pid));
      }
      if(elapsed()>=225000 && idle)break;
      assert.equal(leaks,0);
      await delay(200);
    }
    await stop(origin,headers);
    assert.equal((await exit)[0],0);
  }finally{
    clearTimeout(watchdog);
    if(daemon.exitCode===null && daemon.signalCode===null)daemon.kill();
    await exit;
  }
  const durationMs=elapsed();
  const runs=new Set();
  for(const [i,cwd] of dirs.entries()){
    const history=cli(cwd,['schedule','history']);
    const calls=jobs.get('periodic-job-'+i)??0;
    assert.equal((history.match(/scheduled_at/g)||[]).length,calls);
    assert.equal((history.match(/· done ·/g)||[]).length,calls);
    assert.equal((history.match(/токенов 140\b/g)||[]).length,calls);
    const times=Array.from(history.matchAll(/scheduled_at (\S+) · actual_at (\S+) · run (\S+)/g),
      ([,due,actual,id])=>{
        assert.ok(!runs.has(id));
        runs.add(id);
        const late=Date.parse(actual)-Date.parse(due);
        assert.ok(late>=0 && late<60000);
        return Date.parse(due);
      });
    assert.equal(times.length,calls);
    for(let j=1;j<times.length;j++)assert.equal(times[j-1]-times[j],60000);
  }
  assert.equal(leaks,0);
  assert.ok([...jobs.values()].every(n=>n===3));
  assert.equal(runs.size,6);
  assert.ok(rounds>=14 && seen.size>=2 && latency.length>=800);
  latency.sort((a,b)=>a-b);
  console.log(JSON.stringify({sha256,durationMs,projects:dirs.length,rounds,startupMs,rssBytes,
    jobs:[...jobs.values()],runs:runs.size,probes:latency.length,leaks,
    statusP95Ms:latency[Math.ceil(.95*latency.length)-1],statusMaxMs:latency.at(-1)}));
  assert.ok(startupMs>0 && startupMs<=2000);
  assert.ok(rssBytes.length>=20 && rssBytes.every(n=>n>0 && n<=200000000));
}

fixture.listen(0,'127.0.0.1');
await once(fixture,'listening');
try{await run();}
finally{fixture.closeAllConnections();fixture.close();}
