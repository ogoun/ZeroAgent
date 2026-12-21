import {test, expect} from '@playwright/test';
import {execFile, spawnSync} from 'node:child_process';
import {promisify} from 'node:util';
import {readdirSync} from 'node:fs';
import {resolve} from 'node:path';
import {DatabaseSync} from 'node:sqlite';
import {withLocalModel} from './test-model.js';

for(const recover of [false,true]){
  test('partial token data reserves the budget '+(recover?'on recovery':'on completion'),async({page},info)=>{
    let calls=0;
    await withLocalModel(page,info,(_,response)=>{
      if(++calls===1)return {index:0,id:'files',type:'function',
        function:{name:'glob',arguments:JSON.stringify({pattern:'*.txt'})}};
      response.writeHead(200,{'Content-Type':'text/event-stream'});
      const event=(choices,usage)=>response.write('data: '+JSON.stringify({model:'fixture',choices,usage})+'\n\n');
      event([{index:0,delta:{role:'assistant',content:'Done'},finish_reason:null}]);
      event([{index:0,delta:{},finish_reason:'stop'}]);
      event([],{prompt_tokens:1100,completion_tokens:10,total_tokens:1110});
      response.end('data: [DONE]\n\n');
    },async({cwd,home,endpointUrl})=>{
      const exe=process.env.BFG_TEST_BIN||'bfg';
      const env={...process.env,ZA_LANG:'ru', ZA_HOME:home, LLAMA_URL:endpointUrl};
      delete env.ZA_MEMORY_TOKEN;
      delete env.ZAM_TOKEN;
      const opts={cwd,env,encoding:'utf8',windowsHide:true,timeout:15000};
      function cli(...args){
        const r=spawnSync(exe,args,{...opts,input:'y\n'});
        expect(r.status,r.stderr).toBe(0);
        return r.stdout+r.stderr;
      }
      cli('schedule','add','--every','3600','--daily-tokens','4000','summarize');
      const dir=resolve(home,'projects',readdirSync(resolve(home,'projects'))[0]);
      const db=new DatabaseSync(resolve(dir,'schedule.db'));
      try{
        db.exec("UPDATE jobs SET due=unixepoch()-1");
        if(recover)db.exec("CREATE TRIGGER fail_complete BEFORE UPDATE OF outcome ON history WHEN NEW.outcome LIKE 'done%' BEGIN SELECT RAISE(ABORT,'simulated history failure'); END");
        const tick=await promisify(execFile)(exe,['schedule','tick'],opts).catch(e=>e);
        expect(calls,tick.stderr).toBe(2);
        if(recover){
          expect(tick.stderr).toContain('simulated history failure');
          db.exec('DROP TRIGGER fail_complete');
          cli('schedule','tick');
        }
        const history=cli('schedule','history');
        expect(history).toContain('полный лимит запуска');
        expect(history).toContain('done-token-limit');
        expect(cli('schedule','list')).toContain('paused');
        const cost=JSON.parse(cli('cost','--json')).totals;
        expect(cost).toMatchObject({requests:2,metered:1,input:1100,output:10});
        expect(cli('schedule','tick')).not.toContain('scheduled_at');
        expect(calls).toBe(2);
      }finally{db.close();}
    },{script:true});
  });
}

const damagedUsage = new Map([
  ['missing usage','DELETE FROM usage'],
  ['incorrect total','UPDATE usage SET input=1, cached=0, output=0'],
  ['wrong request',"UPDATE events SET payload=json_set(payload,'$.effect_key','another') WHERE kind='model.request'"],
  ['wrong actor',"UPDATE events SET actor='runtime' WHERE kind='model.usage'"],
  ['wrong sequence',"UPDATE usage SET seq=(SELECT seq FROM events WHERE kind='model.request' LIMIT 1)"],
  ['wrong endpoint',"UPDATE usage SET model='different'"],
]);
for (const scenario of ['normal','mismatch',...damagedUsage.keys(),'manual pause','daily budget','last run']) {
  test('scheduler reconciles a committed run after history failure: '+scenario,
  async ({page},info)=>{
    test.setTimeout(45000);
    let requests=0;
    await withLocalModel(page,info,(_,response)=>{
      requests++;
      response.writeHead(200,{'Content-Type':'text/event-stream'});
      const event=(choices,usage)=>response.write('data: '+JSON.stringify({model:'fixture',choices,usage})+'\n\n');
      event([{index:0,delta:{role:'assistant',content:'Ответ принят'},finish_reason:null}]);
      event([{index:0,delta:{},finish_reason:'stop'}]);
      event([],{prompt_tokens:1100,completion_tokens:10,total_tokens:1110});
      response.end('data: [DONE]\n\n');
    },async({cwd,home,endpointUrl})=>{
      const exe=process.env.BFG_TEST_BIN||'bfg';
      const env={...process.env,ZA_LANG:'ru', ZA_HOME:home, LLAMA_URL:endpointUrl};
      delete env.ZA_MEMORY_TOKEN;
      delete env.ZAM_TOKEN;
      const opts={cwd,env,encoding:'utf8',windowsHide:true,timeout:15000};
      function cli(...args){
        const r=spawnSync(exe,['schedule',...args],{...opts,input:'y\n'});
        expect(r.status,r.stderr).toBe(0);
        return r.stdout+r.stderr;
      }
      const at=new Date(Date.now()+2200);
      const recurring=['daily budget','last run','manual pause'].includes(scenario) ||
        (damagedUsage.has(scenario) && scenario!=='missing usage');
      if(recurring){
        const limits=scenario==='last run'?['--max-runs','1']:['--daily-tokens','4000'];
        cli('add','--every','3600',...limits,'summarize');
      } else {
        cli('add','--at',at.toISOString(),'summarize');
      }
      const dir=resolve(home,'projects',readdirSync(resolve(home,'projects'))[0]);
      const db=new DatabaseSync(resolve(dir,'schedule.db'));
      try {
        db.exec("CREATE TRIGGER fail_complete BEFORE UPDATE OF outcome ON history WHEN NEW.outcome LIKE 'done%' BEGIN SELECT RAISE(ABORT,'simulated history failure'); END");
        if(recurring){
          db.exec("UPDATE jobs SET due=unixepoch()-1");
          if(scenario==='daily budget'){
            db.exec("INSERT INTO history VALUES(1,unixepoch()-3601,unixepoch()-3601,'done','earlier')");
            db.exec("INSERT INTO charges SELECT job,scheduled,2900 FROM history");
          }
        }else await new Promise(resolve=>setTimeout(resolve,Math.max(0,at-Date.now())));
        const error=await promisify(execFile)(exe,['schedule','tick'],opts).catch(e=>e);
        expect(error.stderr).toContain('simulated history failure');
        expect(requests).toBe(1);
        expect(cli('history')).toContain('running');
        db.exec('DROP TRIGGER fail_complete');
        const journal=new DatabaseSync(resolve(dir,'journal.db'));
        try {
          expect(journal.prepare('SELECT status FROM runs').get().status).toBe('done');
          if(scenario==='mismatch')journal.exec('UPDATE runs SET generation=generation+1');
          if(damagedUsage.has(scenario))journal.exec(damagedUsage.get(scenario));
        } finally {journal.close();}
        if(scenario==='manual pause')cli('pause','1');
        const tick=cli('tick');
        expect(tick).not.toContain('scheduled_at');
        const history=cli('history');
        if(scenario==='mismatch'){
          expect(history).toContain('unknown');
          expect(cli('list')).toContain('paused');
        } else {
          expect(history).toContain('done');
          expect(history).toContain(damagedUsage.has(scenario)?'полный лимит запуска':'токенов 1110');
          if(damagedUsage.has(scenario)){
            expect(db.prepare('SELECT count(*) AS n FROM charges').get().n).toBe(0);
            if(recurring)expect(history).toContain('done-token-limit');
          }
          if(scenario==='last run')expect(history).toContain('done-daily-limit');
          if(scenario==='daily budget')expect(history).toContain('done-token-limit');
          expect(cli('list')).toContain(recurring?'paused':'finished');
        }
        expect(cli('tick')).not.toContain('scheduled_at');
        expect(cli('history')).toBe(history);
        expect(requests).toBe(1);
      } finally {db.close();}
    },{script:true});
  });
}
