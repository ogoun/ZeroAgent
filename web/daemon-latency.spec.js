import {test, expect} from '@playwright/test';
import {spawn,execFileSync} from 'node:child_process';
import {once} from 'node:events';
import {mkdirSync} from 'node:fs';
import {pair,rss,stop} from './daemon-client.mjs';
import {createHash} from 'node:crypto';
import {readFileSync} from 'node:fs';

// Spawn to an authenticated JSON response after both SQLite databases have
// been checked. No browser, downloaded model, real project or job is required.
test('NFR-01 and NFR-09 for two schedules and the paired daemon API',async({},info)=>{
  test.skip(!process.env.BFG_TEST_NFR || !process.env.BFG_TEST_BIN);
  test.setTimeout(80000);
  const bin=process.env.BFG_TEST_BIN;
  const samples={sha256:createHash('sha256').update(readFileSync(bin)).digest('hex'),
    startupMs:[],rssBytes:[],projects:2};
  for(let n=0;n<10;n++){
    const dirs=['alpha','beta'].map(s=>info.outputPath(s+n));
    const env={...process.env, ZA_HOME:info.outputPath('profile'+n), LLAMA_URL:'http://127.0.0.1:1'};
    delete env.ZAM_TOKEN;
    delete env.ZA_MEMORY_TOKEN;
    for(const dir of dirs){
      mkdirSync(dir,{recursive:true});
      execFileSync(bin,['schedule','list'],{cwd:dir,env,windowsHide:true,stdio:'ignore',timeout:6000});
    }
    const start=performance.now();
    const daemon=spawn(bin,['daemon',...dirs.flatMap(p=>['--project',p])],{cwd:dirs[0],env,windowsHide:true});
    const exit=once(daemon,'exit');
    try{
      const {origin,headers}=await pair(daemon);
      let state;
      do{
        const res=await fetch(origin+'/api/daemon',{headers,signal:AbortSignal.timeout(4000)});
        if(res.status!==200)throw Error('authenticated status unavailable');
        state=await res.json();
        if(performance.now()-start>5000)throw Error('scheduler startup timeout');
      }while(!state.rounds);
      samples.startupMs.push(performance.now()-start);
      expect(state.projects.map(x=>x.state)).toEqual(['idle','idle']);
      samples.rssBytes.push(rss(daemon.pid));
      await stop(origin,headers);
      expect((await exit)[0]).toBe(0);
    }finally{
      if(daemon.exitCode===null && daemon.signalCode===null)daemon.kill();
      await exit;
    }
  }
  await info.attach('daemon-samples',{body:JSON.stringify(samples),contentType:'application/json'});
  console.log('daemon NFR',JSON.stringify(samples));
  for(const [name,limit] of Object.entries({startupMs:2000,rssBytes:200000000})){
    expect(Math.min(...samples[name])).toBeGreaterThan(0);
    expect(Math.max(...samples[name])).toBeLessThanOrEqual(limit);
  }
});
