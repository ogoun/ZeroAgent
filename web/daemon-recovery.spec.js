import {test, expect} from '@playwright/test';
import {spawn,spawnSync} from 'node:child_process';
import {once} from 'node:events';
import {readdirSync} from 'node:fs';
import {resolve} from 'node:path';
import {DatabaseSync} from 'node:sqlite';
import {withLocalModel} from './test-model.js';

const bin=process.env.BFG_TEST_BIN||'bfg';

test('headless daemon dies after journal commit and recovers exactly one charge',async({page},info)=>{
  test.setTimeout(40000);
  const responses=[];
  await withLocalModel(page,info,(_,response)=>{
    responses.push(response);
    response.writeHead(200,{'Content-Type':'text/event-stream'});
    response.write(': waiting for schedule writer lock\n\n');
  },async({cwd,home,endpointUrl})=>{
    const env={...process.env,ZA_HOME:home,LLAMA_URL:endpointUrl};
    delete env.ZA_LANG;
    delete env.ZAM_TOKEN;
    delete env.ZA_MEMORY_TOKEN;
    const scheduleIn=(environment,...args)=>{
      const r=spawnSync(bin,['schedule',...args],{cwd,env:environment,input:'y\n',encoding:'utf8',timeout:10000,windowsHide:true});
      expect(r.status,r.stderr).toBe(0);
      return r.stdout+r.stderr;
    };
    const schedule=(...args)=>scheduleIn(env,...args);
    const russian=(...args)=>scheduleIn({...env,ZA_LANG:'ru'},...args);
    schedule('add','--every','3600','--max-runs','1','summarize');
    const projects=resolve(home,'projects');
    const dir=resolve(projects,readdirSync(projects)[0]);
    const db=new DatabaseSync(resolve(dir,'schedule.db'));
    // The restarted writer can briefly own the exclusive commit lock while
    // the test reader polls for the recovered charge.
    db.exec('PRAGMA busy_timeout=1000');
    const snapshot=()=>db.prepare('SELECT outcome,run,state,tokens FROM history h JOIN jobs j ON j.id=h.job LEFT JOIN charges USING(job,scheduled)').all();
    const daemon=async f=>{
      const proc=spawn(bin,['daemon','--headless'],{cwd,env,windowsHide:true,stdio:'ignore'});
      const closed=once(proc,'close');
      try {await f();}
      finally {
        if(proc.exitCode===null && proc.signalCode===null)proc.kill('SIGKILL');
        await closed;
      }
    };
    try {
      db.exec('UPDATE jobs SET due=unixepoch()-1');
      let run;
      await daemon(async()=>{
        await expect.poll(()=>responses.length,{timeout:10000}).toBe(1);
        expect(schedule('tick')).toContain('Another process is checking jobs.');
        expect(russian('tick')).toContain('другим процессом');
        db.exec('BEGIN IMMEDIATE');
        const [claim]=snapshot();
        expect(claim).toMatchObject({outcome:'running',state:'active',tokens:null});
        run=claim.run;
        const journal=new DatabaseSync(resolve(dir,'journal.db'),{readOnly:true});
        try {
          const delta={role:'assistant',content:'Done'};
          const usage={prompt_tokens:1100,completion_tokens:10,total_tokens:1110};
          responses[0].end('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason:'stop'}],usage})+'\n\ndata: [DONE]\n\n');
          const query=journal.prepare('SELECT status FROM runs WHERE id=?');
          const id=Buffer.from(run.replaceAll('-',''),'hex');
          await expect.poll(()=>query.get(id)?.status,{timeout:5000,intervals:[10,20,50]}).toBe('done');
          expect(snapshot()).toEqual([claim]);
        } finally {journal.close();}
      });
      db.exec('ROLLBACK');
      expect(snapshot()).toEqual([{run,outcome:'running',tokens:null,state:'active'}]);
      await daemon(async()=>{
        await expect.poll(snapshot,{timeout:10000}).toEqual([{run,outcome:'done-daily-limit',tokens:1110,state:'paused'}]);
      });
      const history=schedule('history');
      expect(history).toContain(run);
      expect(history).toContain('1110 tokens');
      const historyRu=russian('history');
      expect(historyRu).toContain(run);
      expect(historyRu).toContain('токенов 1110');
      expect(schedule('tick')).not.toContain('scheduled_at');
      expect(schedule('history')).toBe(history);
      expect(responses).toHaveLength(1);
    } finally {db.close();}
  },{script:true});
});
