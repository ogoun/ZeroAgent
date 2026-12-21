import {test,expect} from '@playwright/test';
import {execFile} from 'node:child_process';
import {mkdtempSync,readFileSync,readdirSync,writeFileSync} from 'node:fs';
import {resolve} from 'node:path';
import {DatabaseSync} from 'node:sqlite';
import {promisify} from 'node:util';
import {withLocalModel} from './test-model.js';

const execute=promisify(execFile);
const rounds=20;
const path='state.txt';
const state=i=>'revision-'+String(i).padStart(3,'0');
const actions=i=>[
  ['glob',{pattern:'*.txt'}],
  ['search',{pattern:state(i),path:'.'}],
  ['read',{path}],
  ['edit',{path,old:state(i),new:state(i+1)}],
  ['read',{path}],
  ['answer']
];

// turn.finished precedes tools. Include the transition to the next model
// turn, or the final transition to done. Only one call is allowed per turn.
function samples(db){
  const rows=db.prepare(`SELECT hex(run_id) AS id,ts,kind,payload FROM events
    WHERE kind IN ('turn.started','turn.finished','model.usage','tool.finished','run.status')
    ORDER BY seq`).all();
  const result=[];
  let turn;
  for(const {id,ts,kind,payload} of rows){
    const data=JSON.parse(payload);
    if(kind==='run.status' && data.to==='running'){
      expect(turn).toBeUndefined();
      expect(data.from).toBe('queued');
      continue;
    }
    if(kind==='run.status')expect(data.to).toBe('done');
    if(kind==='turn.started'||kind==='run.status'){
      if(turn){
        expect(id).toBe(turn.id);
        expect(turn.model).toBeGreaterThanOrEqual(0);
        expect(turn.finished).toBe(true);
        const name=turn.tool?.name??'answer';
        expect(name).toBe(actions(0)[result.length%actions(0).length][0]);
        expect(kind==='run.status').toBe(name==='answer');
        const ms=Date.parse(ts)-turn.start-turn.model-(turn.tool?.duration_ms??0);
        // SQLite UTC timestamps are truncated to milliseconds by Date.parse.
        expect(ms).toBeGreaterThanOrEqual(-1);
        result.push({name,ms});
      }
      turn=kind==='turn.started'?{id,start:Date.parse(ts)}:undefined;
      continue;
    }
    expect(turn?.id).toBe(id);
    if(kind==='model.usage'){
      expect(turn.model).toBeUndefined();
      turn.model=data.duration_ms;
    }else if(kind==='turn.finished'){
      expect(turn.finished).toBeUndefined();
      expect(data.rejected).toBe(0);
      turn.finished=true;
    }else{
      expect(turn.finished).toBe(true);
      expect(turn.tool).toBeUndefined();
      expect(data.is_error).toBe(false);
      expect(data.duration_ms).toBeGreaterThanOrEqual(0);
      turn.tool=data;
    }
  }
  expect(turn).toBeUndefined();
  return result;
}

test('NFR-02 includes transitions and serial tools with concurrent progress reads',async({page},info)=>{
  test.skip(!process.env.BFG_TEST_NFR,'Opt in on a release build');
  test.setTimeout(120000);
  const parent=process.env.BFG_TEST_NFR_PROFILE;
  const separate=parent ? mkdtempSync(resolve(parent,'turn-profile-')) : undefined;
  console.log('NFR-02 profile', separate ? 'separate' : 'beside workspace');
  let round=0,index=0,active=false,monitor,profile,workspace;
  const checks=[],history=[],previous=[];
  const commits=process.env.BFG_TEST_WAL_TRACE ? [] : undefined;
  async function observe(){
    const env={...process.env,ZA_HOME:profile};
    delete env.ZAM_TOKEN;
    delete env.ZA_MEMORY_TOKEN;
    while(active){
      const {stdout}=await execute(process.env.BFG_TEST_BIN||'bfg',['progress','--json'],
        {cwd:workspace,env,windowsHide:true,timeout:5000});
      const {root,agents}=JSON.parse(stdout);
      if(agents.length===1 && agents[0].status==='running')checks.push(root);
      await new Promise(done=>setTimeout(done,25));
    }
  }
  await withLocalModel(page,info,(messages,response)=>{
    if(!monitor){
      active=true;
      monitor=observe().catch(error=>error);
    }
    if(!index){
      const request=JSON.stringify(messages);
      history.push(Buffer.byteLength(request));
      previous.push([...request.matchAll(/Completed revision (\d+)\./g)].map(match=>Number(match[1])));
    }
    const [name,args]=actions(round)[index++]||['answer'];
    if(name!=='answer')return {index:0,id:'round'+round+'call'+index,type:'function',
      function:{name,arguments:JSON.stringify(args)}};
    response.writeHead(200,{'Content-Type':'text/event-stream'});
    const answer={role:'assistant',content:'Completed revision '+round+'.'};
    for(const [delta,finish_reason] of [[answer,null],[{},'stop']])
      response.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
    response.end('data: [DONE]\n\n');
  },async({cwd,home,ready})=>{
    profile=home;
    workspace=cwd;
    writeFileSync(resolve(cwd,path),state(0));
    writeFileSync(resolve(cwd,'other.txt'),'unrelated');
    try{
      for(;round<rounds;round++){
        index=0;
        const text='Advance to '+state(round+1)+' and verify the file. '+
          ('Reference data '+String(round).padStart(2,'0')+' ').repeat(108);
        await page.getByLabel('Задача',{exact:true}).fill(text);
        await page.getByLabel('Отправить',{exact:true}).click();
        await expect(page.locator('.feed')).toContainText('Completed revision '+round+'.');
        await ready();
        expect(index).toBe(actions(round).length);
        expect(readFileSync(resolve(cwd,path),'utf8')).toBe(state(round+1));
      }
    }finally{
      active=false;
      const error=await monitor;
      if(error)throw error;
    }
  },{script:true,home:separate,commits});
  if(commits){
    for(const [name,items] of [['ordinary',commits.filter(x=>x.durable===false)],
      ['durable',commits.filter(x=>x.durable)],['maintenance',commits.filter(x=>x.checkpointUs!==undefined)]]){
      const slow=items.filter(x=>Math.max(x.commitUs||0,x.checkpointUs||0,x.prepareUs||0)>20000);
      const checkpoint=x=>x.after?.[1]>x.before?.[1];
      console.log('NFR-02 WAL',name,items.length,slow.length,'checkpoint',items.filter(checkpoint).length,
        'slow checkpoint',slow.filter(checkpoint).length,JSON.stringify(slow.slice(0,4)));
    }
  }
  const folder=resolve(profile,'projects');
  const db=new DatabaseSync(resolve(folder,readdirSync(folder)[0],'journal.db'),{readOnly:true});
  try{
    const values=samples(db);
    expect(values).toHaveLength(rounds*actions(0).length);
    expect(history).toHaveLength(rounds);
    const peak=Math.max(...history);
    const observed=new Set(checks).size;
    console.log('NFR-02 peak request bytes, initial bytes, active runs observed',peak,history[0],observed);
    // The terminal carries at most four prior pairs within an 8192-byte budget.
    for(let i=0;i<rounds;i++){
      expect(previous[i]).toEqual(Array.from({length:i},(_,n)=>n).slice(-4));
    }
    expect(Math.min(...history.slice(4))-history[0]).toBeGreaterThan(8000);
    expect(observed).toBeGreaterThanOrEqual(rounds/2);
    for(const name of ['all','glob','search','read','edit','answer']){
      const ms=values.filter(x=>name==='all'||x.name===name).map(x=>x.ms).sort((a,b)=>a-b);
      const p95=ms[Math.ceil(ms.length*0.95)-1];
      console.log('NFR-02 tool, n, p95 ms, max ms',name,ms.length,p95,ms.at(-1));
      if(name==='all')expect.soft(p95).toBeLessThanOrEqual(50);
    }
  }finally{db.close();}
});
