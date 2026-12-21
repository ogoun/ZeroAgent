// Run from web via npm run evidence. Keep only the reviewed artifacts in the manifest.
import {createHash} from 'node:crypto';
import {spawnSync} from 'node:child_process';
import {mkdirSync, mkdtempSync, readFileSync, writeFileSync, lstatSync, readdirSync} from 'node:fs';
import {DatabaseSync} from 'node:sqlite';
import {isAbsolute, join, resolve} from 'node:path';
import {fileURLToPath} from 'node:url';
import assert from 'node:assert/strict';

const bin = process.env.BFG_TEST_BIN;
assert(bin && isAbsolute(bin), 'BFG_TEST_BIN must point to the absolute path of the tested bfg');
const web = fileURLToPath(new URL('.',import.meta.url));
const build = resolve(web,'../crates/zero-agent/src/ui/assets');
const digest = data => createHash('sha256').update(data).digest('hex');
function hash(path) {
  assert(lstatSync(path).isFile(), 'Expected a regular file');
  return digest(readFileSync(path));
}
function inputs(){
  return {
    binary:hash(bin),
    assets:Object.fromEntries(['app.js','app.css','index.html','timeline.js','timeline.css'].map(f=>[f,hash(join(build,f))])),
    test:Object.fromEntries(['evidence.mjs','evidence.spec.js','test-model.js','playwright.config.js',
      'package.json','package-lock.json','App.svelte','Tree.svelte','style.css','session.js','main.js','index.html',
      'receipts.js','public/timeline.js','public/timeline.css']
      .map(f=>[f,hash(join(web,f))]))
  };
}
function inspect(folder){
  const files={};
  for (const [file,w,h] of [['desktop.png',1280,800],['mobile.png',390,844],
                            ['answered.png',390,844],['session.webm']]){
    const path=join(folder,file);
    assert(lstatSync(path).isFile(),file);
    const data=readFileSync(path);
    assert(data.length>1000,'Truncated '+file);
    if(w){
      assert.equal(data.subarray(0,8).toString('hex'),'89504e470d0a1a0a');
      assert.equal(data.readUInt32BE(16),w);
      assert.equal(data.readUInt32BE(20),h);
    }else{
      assert.equal(data.readUInt32BE(0),0x1a45dfa3);
    }
    files[file]={bytes:data.length,sha256:digest(data)};
  }
  return files;
}
// Resolve the local fixture only. Never take a path or SQL from a manifest.
function journal(folder){
  function dir(parent,child) {
    const path=join(parent,child);
    assert(lstatSync(path).isDirectory(),'Missing or linked evidence directory');
    return path;
  }
  function unique(parent) {
    const entries=readdirSync(parent,{withFileTypes:true}).filter(e=>e.isDirectory());
    assert.equal(entries.length,1,'Expected an isolated browser run');
    return dir(parent,entries[0].name);
  }
  const project=unique(dir(dir(unique(dir(folder,'work')),'profile'),'projects'));
  const path=join(project,'journal.db');
  const sha256=hash(path);
  const db=new DatabaseSync(path,{readOnly:true,enableDoubleQuotedStringLiterals:false});
  try {
    db.exec('PRAGMA trusted_schema=OFF; PRAGMA query_only=ON; BEGIN');
    const runs=db.prepare('SELECT id,status FROM runs LIMIT 2').all();
    assert.equal(runs.length,1);
    const [{id,status}]=runs;
    assert.equal(status,'done');
    const hex=Buffer.from(id).toString('hex');
    assert.equal(hex.length,32);
    const run=hex.replace(/^(.{8})(.{4})(.{4})(.{4})(.{12})$/,'$1-$2-$3-$4-$5');
    const events=db.prepare(`SELECT seq,kind,payload FROM events WHERE run_id=?
      AND kind IN ('interrupt.opened','interrupt.resolved','tool.finished','run.status')
      ORDER BY seq LIMIT 32`).all(id).map(e=>({...e,p:JSON.parse(e.payload)}));
    const pick=(kind,test)=>{
      const matched=events.filter(e=>e.kind===kind && test(e.p));
      assert.equal(matched.length,1,'Expected a single '+kind);
      return matched[0];
    };
    const opened=pick('interrupt.opened',p=>p.kind==='input' && p.payload.call_id==='choice');
    assert.deepEqual(opened.p.payload.options,['Сборка','Тесты']);
    const paused=pick('run.status',p=>p.to==='paused' && p.reason==='needs_input');
    const answered=pick('interrupt.resolved',p=>p.id===opened.p.id && p.response.answer==='Тесты');
    const ended=pick('tool.finished',p=>p.call_id==='choice' && p.name==='ask_user' && p.is_error===false);
    const done=pick('run.status',p=>p.to==='done');
    const sequence=[opened,paused,answered,ended,done].map(e=>e.seq);
    assert(sequence.every((seq,i)=>!i || seq>sequence[i-1]),'Wrong decision order');
    return {run,status,sha256,opened:opened.seq,answered:answered.seq,toolFinished:ended.seq,
      screenshots:{'desktop.png':paused.seq,'mobile.png':paused.seq,'answered.png':done.seq}};
  }finally{db.close();}
}
const before=inputs();
const collect=folder=>({version:2,provider:'fixture',exit:0,inputs:before,
  journal:journal(folder),files:inspect(folder)});
const [action,folder,...extra]=process.argv.slice(2);
if(action==='--verify' && folder && !extra.length){
  const record=JSON.parse(readFileSync(join(folder,'evidence.json'),'utf8'));
  assert.deepEqual(record,collect(folder));
  console.log('Verified',resolve(folder));
}else{
  assert(!action,'Usage: npm run evidence [-- --verify FOLDER]');
  const root=resolve(web,'../target/ui-evidence');
  mkdirSync(root,{recursive:true});
  const out=mkdtempSync(join(root,'run-'));
  const cli=join(web,'node_modules/@playwright/test/cli.js');
  const result=spawnSync(process.execPath,[cli,'test','evidence.spec.js','--workers=1',
    '--output',join(out,'work'),'--reporter=line'],{cwd:web,stdio:'inherit',
    env:{...process.env,BFG_EVIDENCE_DIR:out}});
  if(result.error)throw result.error;
  assert.equal(result.status,0,'Browser check failed');
  assert.deepEqual(before,inputs(),'Test inputs changed during capture');
  const manifest=collect(out);
  writeFileSync(join(out,'evidence.json'),JSON.stringify(manifest,null,2)+'\n',{flag:'wx'});
  console.log('Evidence',out);
}
