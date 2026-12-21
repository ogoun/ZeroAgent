import {test as base, expect} from '@playwright/test';
import {DatabaseSync} from 'node:sqlite';
import {appendFileSync,copyFileSync,existsSync,linkSync,mkdirSync,readFileSync,readdirSync,writeFileSync} from 'node:fs';
import {execFileSync} from 'node:child_process';
import {resolve} from 'node:path';
import {fileURLToPath} from 'node:url';
import {withLocalModel} from './test-model.js';

const exe=process.platform==='win32'?'sqlx.exe':'sqlx';
const test=base.extend({
  fixture:[async({},use,info)=>{
    const dir=resolve(info.project.outputDir,'sqlx-fixture-'+info.workerIndex);
    mkdirSync(dir,{recursive:true});
    const bin=resolve(dir,exe);
    execFileSync('rustc',[fileURLToPath(new URL('./sqlx-fixture.rs',import.meta.url)),'-o',bin],
      {cwd:dir,windowsHide:true});
    await use(bin);
  },{scope:'worker'}],
});

function assertReceipt(home,success) {
  const dir=resolve(home,'projects');
  const db=new DatabaseSync(resolve(dir,readdirSync(dir)[0],'journal.db'),{readOnly:true});
  try {
    const records=db.prepare("SELECT payload FROM events WHERE kind='tool.finished'").all();
    expect(records.map(r=>JSON.parse(r.payload).is_error)).toEqual([!success]);
    expect(JSON.stringify(records)).not.toContain('private SQLx output');
    const journal=db.prepare("SELECT payload FROM events").all();
    expect(JSON.stringify(journal)).not.toMatch(/private_details|CREATE TABLE|CREATE INDEX|by_private_label|private SQLx output/i);
  } finally {db.close();}
}

if(process.env.BFG_TEST_SQLX) test('SQLx CLI applies a real local migration after consent',async({page},info)=>{
  const cmd='sqlx migrate run --database-url sqlite://data/app.db';
  const tool={index:0,id:'apply',type:'function',function:{name:'bash',arguments:JSON.stringify({cmd})}};
  await withLocalModel(page,info,()=>tool,async({cwd,home,ready})=>{
    const file=resolve(cwd,'data/app.db');
    mkdirSync(resolve(cwd,'data'));
    mkdirSync(resolve(cwd,'migrations'));
    const db=new DatabaseSync(file);
    db.exec('CREATE TABLE data(id); INSERT INTO data(id) VALUES(7)');
    db.close();
    const before=readFileSync(file);
    writeFileSync(resolve(cwd,'migrations/001_notes.sql'),'CREATE TABLE notes (id INTEGER PRIMARY KEY, label TEXT NOT NULL);');
    const send=async(task)=>{
      await page.getByLabel('Задача',{exact:true}).fill(task);
      await page.getByLabel('Отправить',{exact:true}).click();
    };
    await send('Примени миграции к автономной копии');
    const warning=page.locator('.warning');
    await expect(warning).toContainText('Ожидают применения (1) — 1',{timeout:10000});
    await expect(warning).toContainText('Новых таблиц — 1, индексов — 0');
    await page.reload();
    await expect(warning).toContainText('Ожидают применения (1) — 1');
    expect(readFileSync(file).equals(before)).toBe(true);
    await page.getByText('Продолжить (y)').click();
    await ready();
    assertReceipt(home,true);
    const after=new DatabaseSync(file,{readOnly:true});
    try {
      expect(after.prepare('SELECT * FROM data').get().id).toBe(7);
      expect(after.prepare('SELECT * FROM notes').all()).toEqual([]);
      expect(after.prepare('SELECT version,success FROM _sqlx_migrations').all()).toEqual([{version:1,success:1}]);
    } finally {after.close();}
    writeFileSync(resolve(cwd,'migrations/002_second.sql'),'CREATE TABLE second (id INTEGER);');
    writeFileSync(resolve(cwd,'migrations/003_label.sql'),'CREATE INDEX by_private_label ON notes(label, id);');
    writeFileSync(resolve(cwd,'migrations/004_third.sql'),'CREATE TABLE third (id INTEGER);');
    writeFileSync(resolve(cwd,'migrations/005_second.sql'),'CREATE INDEX by_second ON second(id);');
    await send('Примени следующие четыре миграции');
    await expect(warning).toContainText('Ожидают применения (4) — 2, 3, 4, 5',{timeout:10000});
    await expect(warning).toContainText('Новых таблиц — 2, индексов — 2');
    await expect(warning).not.toContainText('by_private_label');
    await page.reload();
    await expect(warning).toContainText('Новых таблиц — 2, индексов — 2');
    await expect(page.getByText('Отмена (N)')).toBeFocused();
    await page.getByText('Продолжить (y)').click();
    await ready();
    const verified=new DatabaseSync(file,{readOnly:true});
    try {
      expect(verified.prepare('SELECT version FROM _sqlx_migrations WHERE success=1 ORDER BY version').all())
        .toEqual([{version:1},{version:2},{version:3},{version:4},{version:5}]);
      expect(verified.prepare("PRAGMA index_info('by_private_label')").all().map(row=>row.name)).toEqual(['label','id']);
      expect(verified.prepare("PRAGMA index_info('by_second')").all().map(row=>row.name)).toEqual(['id']);
      expect(verified.prepare('SELECT * FROM data').get().id).toBe(7);
      expect(verified.prepare('SELECT * FROM second,third').all()).toEqual([]);
    } finally {verified.close();}
    await send('/migrations data/app.db');
    await expect(page.getByText(/Ожидают применения \(0\) — нет/)).toBeVisible();
    await ready();
  },{sqlx:process.env.BFG_TEST_SQLX});
});

for(const scenario of ['accept','cancel','db','script','wal','program']){
  test('SQLx local migration approval, '+scenario,async({page,fixture},info)=>{
    const sqlx=info.outputPath(exe);
    copyFileSync(fixture,sqlx);
    const cmd='sqlx migrate run --database-url sqlite://data/app.db';
    const tool={index:0,id:'apply',type:'function',function:{name:'bash',arguments:JSON.stringify({cmd})}};
    await withLocalModel(page,info,()=>tool,async({cwd,home,ready})=>{
      const dbPath=resolve(cwd,'data/app.db'),script=resolve(cwd,'migrations/001_private_details.sql');
      mkdirSync(resolve(cwd,'data'));
      mkdirSync(resolve(cwd,'migrations'));
      const db=new DatabaseSync(dbPath);
      db.exec('CREATE TABLE data(id)');
      db.close();
      writeFileSync(script,'CREATE TABLE first(id);');
      await page.setViewportSize({width:390,height:780});
      await page.getByLabel('Задача',{exact:true}).fill('Примени миграции к автономной копии');
      await page.getByLabel('Отправить',{exact:true}).click();
      const warning=page.locator('.warning');
      await expect(warning).toContainText('Ожидают применения (1) — 1',{timeout:10000});
      await expect(warning).toContainText('23 Б');
      await expect(page.getByText('Отмена (N)')).toBeFocused();
      await page.reload();
      await expect(warning).toContainText('Ожидают применения (1) — 1');
      await expect(page.locator('body')).not.toContainText('private_details');
      await expect(page.locator('body')).not.toContainText('CREATE TABLE');
      expect(existsSync(resolve(cwd,'invoked.txt'))).toBe(false);
      if(scenario==='script')writeFileSync(script,'CREATE TABLE other(id);');
      if(scenario==='db'){
        const writer=new DatabaseSync(dbPath);
        writer.exec('INSERT INTO data(id) VALUES(2)');
        writer.close();
      }
      if(scenario==='wal')writeFileSync(dbPath+'-wal','');
      if(scenario==='program')appendFileSync(sqlx,'changed');
      await page.getByText(scenario==='cancel'?'Отмена (N)':'Продолжить (y)').click();
      await ready();
      const invoked=resolve(cwd,'invoked.txt');
      expect(existsSync(invoked)).toBe(scenario==='accept');
      if(scenario==='accept'){
        expect(readFileSync(invoked,'utf8')).toBe('once');
        // The fixture exits zero without touching the SQLx history.
        assertReceipt(home,false);
      }
      await expect(page.locator('body')).not.toContainText('private SQLx output');
    },{sqlx});
  });
}

for(const scenario of ['disabled','project','env','batch','options','link-db','link-script','trigger','unknown-column','other-table','conflict']){
  test('SQLx denied before approval, '+scenario,async({page,fixture},info)=>{
    const cmd='sqlx migrate run --database-url sqlite://data/app.db'+(scenario==='options'?' --source migrations':'');
    const tool={index:0,id:'apply',type:'function',function:{name:'bash',arguments:JSON.stringify({cmd})}};
    const sqlx=scenario==='project'?info.outputPath('workspace',exe):fixture;
    await withLocalModel(page,info,()=>tool,async({cwd,ready})=>{
      if(scenario==='project')copyFileSync(fixture,sqlx);
      if(scenario==='env')writeFileSync(resolve(cwd,'.env'),'');
      const file=resolve(cwd,'data/app.db'),script=resolve(cwd,'migrations/001_private_details.sql');
      mkdirSync(resolve(cwd,'data'));
      mkdirSync(resolve(cwd,'migrations'));
      const db=new DatabaseSync(file);
      db.exec('CREATE TABLE data(id); INSERT INTO data(id) VALUES(7)');
      if(scenario==='trigger') db.exec(`
        CREATE TABLE _sqlx_migrations(version INTEGER PRIMARY KEY, description TEXT, installed_on TEXT,
          success INTEGER, checksum BLOB, execution_time INTEGER);
        CREATE TRIGGER on_migration AFTER INSERT ON _sqlx_migrations BEGIN DELETE FROM data; END;
      `);
      db.close();
      const before=readFileSync(file);
      writeFileSync(script,'CREATE TABLE first(id);'+(scenario==='batch'?' DELETE FROM data;':''));
      const next=resolve(cwd,'migrations/002_next.sql');
      if(scenario==='unknown-column')writeFileSync(next,'CREATE INDEX ix ON first(missing);');
      if(scenario==='other-table')writeFileSync(next,'CREATE INDEX ix ON data(id);');
      if(scenario==='conflict')writeFileSync(next,'CREATE TABLE DATA(another);');
      if(scenario==='link-db')linkSync(file,info.outputPath('outside.db'));
      if(scenario==='link-script')linkSync(script,info.outputPath('outside.sql'));
      await page.getByLabel('Задача',{exact:true}).fill('Примени миграции к автономной копии');
      await page.getByLabel('Отправить',{exact:true}).click();
      await expect(page.getByText('Ответ принят',{exact:true})).toBeVisible();
      await ready();
      await expect(page.locator('.warning')).toHaveCount(0);
      expect(existsSync(resolve(cwd,'invoked.txt'))).toBe(false);
      expect(readFileSync(file).equals(before)).toBe(true);
    },{sqlx:scenario==='disabled'?undefined:sqlx});
  });
}
