import {test, expect} from '@playwright/test';
import {execFileSync} from 'node:child_process';
import {copyFileSync,mkdirSync,readdirSync,readFileSync,writeFileSync} from 'node:fs';
import {basename,join} from 'node:path';
import {DatabaseSync} from 'node:sqlite';
import {withLocalModel} from './test-model.js';

for(const mode of ['allow','deny','live'])test('verified SQLite catalog and private row values · '+mode,async({page},info)=>{
  test.skip(!process.env.BFG_TEST_SQLITE_CATALOG,'Build the optional sqlite_catalog example first');
  const live=mode==='live';
  test.skip(live&&!process.env.BFG_TEST_LLAMA);
  test.setTimeout(60000);
  const home=info.outputPath('profile'),cwd=info.outputPath('workspace'),dir=info.outputPath('service');
  for(const path of [dir,home,cwd])mkdirSync(path,{recursive:true});
  const exe=process.env.BFG_TEST_SQLITE_CATALOG,program=join(dir,basename(exe));
  copyFileSync(exe,program);
  const path=join(dir,'catalog.sqlite'),db=new DatabaseSync(path);
  try{
    db.exec("CREATE TABLE книги(id INTEGER PRIMARY KEY, title TEXT DEFAULT 'private-default');"+
      "INSERT INTO книги VALUES(1,'private-title'); CREATE VIEW sample AS SELECT * FROM книги;");
  }finally{db.close()}
  const original=readFileSync(path);
  const inspect=(...args)=>JSON.parse(execFileSync(process.env.BFG_TEST_BIN||'bfg',
    ['mcp','inspect','--program',program,...args],{cwd,env:{...process.env,ZA_HOME:home},windowsHide:true,encoding:'utf8'}));
  const pin=inspect().program_blake3;
  const catalog=inspect('--approve-blake3',pin).catalog_blake3;
  expect(catalog).toMatch(/^[a-f0-9]{64}$/);
  writeFileSync(join(home,'config.toml'),[
    '[[mcp]]','project = '+JSON.stringify(cwd),'alias = "catalog"',
    'tool = "schema"','description = "Узнать поля таблицы из локальной копии"',
    'program = '+JSON.stringify(program),'program_blake3 = "'+pin+'"','catalog_blake3 = "'+catalog+'"',
    'arguments = { table = "string" }',''
  ].join('\n'));
  const calls=[];
  await withLocalModel(page,info,(messages,response,tools)=>{
    calls.push({messages,tools});
    if(calls.length===1)return {index:0,id:'schema',type:'function',function:{
      name:'mcp_catalog',arguments:JSON.stringify({table:'книги'})}};
    response.writeHead(200,{'Content-Type':'text/event-stream'});
    response.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta:{role:'assistant',content:'id и title'},finish_reason:null}]})+'\n\n');
    response.end('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta:{},finish_reason:'stop'}]})+'\n\ndata: [DONE]\n\n');
  },async({ready})=>{
    const input=page.getByLabel('Задача',{exact:true});
    await input.fill('Один раз вызови mcp_catalog с аргументом table равным книги. Выведи имена столбцов через пробел в порядке таблицы, без нумерации. Другие инструменты запрещены.');
    await input.press('Enter');
    const approval=page.locator('.answer');
    await expect(approval).toContainText('[y/N]',{timeout:14000});
    await expect(page.locator('.feed')).toContainText('книги');
    await expect(page.locator('.feed')).toContainText(pin.slice(0,12));
    if(!live){
      expect(calls).toHaveLength(1);
      expect(calls[0].tools.some(t=>t.function.name==='mcp_catalog')).toBe(true);
    }
    if(mode==='deny'){
      await page.keyboard.press('Escape');
      await ready();
      expect(JSON.stringify(calls)).not.toContain('primary_key_position');
      expect(readFileSync(path).equals(original)).toBe(true);
      return;
    }
    await approval.getByRole('button',{name:/\(y\)$/}).click();
    await expect(page.locator('article.delta > div').last()).toHaveText(live?'id title':'id и title',{timeout:20000});
    await ready();
    expect(readFileSync(path).equals(original)).toBe(true);
    if(live)return;
    expect(calls).toHaveLength(2);
    const result=calls[1].messages.at(-1);
    expect(result.role).toBe('tool');
    expect(JSON.stringify(result)).toContain('primary_key_position');
    expect(JSON.stringify(result)).toContain('ordinal');
    expect(result.content).toMatch(/"name":"id".*"ordinal":1.*"name":"title".*"ordinal":2/);
    expect(JSON.stringify(result)).toContain('title');
    expect(JSON.stringify(calls)).not.toContain('private-title');
    expect(JSON.stringify(calls)).not.toContain('private-default');
  },{home,cwd,script:true,live});
  const projects=join(home,'projects');
  const journal=new DatabaseSync(join(projects,readdirSync(projects)[0],'journal.db'),{readOnly:true});
  try{
    const events=journal.prepare('SELECT kind,payload FROM events ORDER BY seq').all();
    for(const marker of ['private-title','private-default'])expect(JSON.stringify(events)).not.toContain(marker);
    const rows=kind=>events.filter(e=>e.kind===kind).map(e=>JSON.parse(e.payload));
    const starts=rows('tool.started'),results=rows('tool.finished');
    expect(starts).toHaveLength(mode==='deny'?0:1);
    expect(results).toHaveLength(starts.length);
    if(starts.length){
      expect(starts[0]).toMatchObject({name:'mcp_catalog',arguments:{table:'книги'},decision:{action:'approved'}});
      expect(results[0]).toMatchObject({name:'mcp_catalog',is_error:false,tainted:true});
    }
    console.log('catalog probe',JSON.stringify({mode,starts:starts.length,
      usage:rows('model.usage').map(e=>e.usage)}));
  }finally{journal.close()}
});
