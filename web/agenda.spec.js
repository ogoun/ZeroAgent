import {test,expect} from '@playwright/test';
import {DatabaseSync} from 'node:sqlite';
import {spawnSync} from 'node:child_process';
import {readdirSync,readFileSync,existsSync} from 'node:fs';
import {resolve} from 'node:path';
import {withLocalModel} from './test-model.js';

test('schedule tabs share a read-only snapshot and leave chat and draft alone',async({page},info)=>{
  let requests=0;
  await withLocalModel(page,info,(_,response)=>{requests++;response.writeHead(500).end()},async({home,cwd,endpointUrl})=>{
    await page.setViewportSize({width:390,height:844});
    const dir=resolve(home,'projects');
    const file=resolve(dir,readdirSync(dir)[0],'schedule.db');
    const env={...process.env,ZA_HOME:home,LLAMA_URL:endpointUrl};
    delete env.ZAM_TOKEN;delete env.ZA_MEMORY_TOKEN;
    const cli=(...args)=>{
      const result=spawnSync(process.env.BFG_TEST_BIN||'bfg',['schedule',...args],{env,cwd,encoding:'utf8',input:'y\n',timeout:15000,windowsHide:true});
      expect(result.status,result.stderr).toBe(0);
    };
    const dialog=page.getByRole('dialog',{name:'Расписание',exact:true});
    const draft=page.getByLabel('Задача',{exact:true});
    const history=await page.locator('.feed').innerText();
    await draft.fill('Сохранить этот черновик');
    const open=async command=>{
      await page.getByLabel('Меню',{exact:true}).click();
      const reply=page.waitForResponse(r=>r.url().endsWith('/api/settings')&&r.request().postDataJSON().schedule);
      await page.locator('nav button[title="/schedule'+command+'"]').click();
      const response=await reply;
      expect(response.status()).toBe(200);
      const raw=await response.text();
      for(const value of ['private','internal',cwd,home])expect(raw).not.toContain(value);
      await expect(dialog).toBeVisible();
    };
    await open('');
    await expect(dialog).toContainText('Нет заданий');
    await page.keyboard.press('Escape');
    expect(existsSync(file)).toBe(false);
    cli('add','--every','3600','private job');
    cli('add','--every','7200','internal report');
    cli('pause','2');
    const db=new DatabaseSync(file);
    try{
      const history=db.prepare('INSERT INTO history(job,scheduled,actual,outcome,run) VALUES(?,?,?,?,?)');
      history.run(1,1111,1200,'skipped',null);
      history.run(2,1222,1222,'done','private-run');
      history.run(2,1333,1333,'internal-state',null);
      db.exec('INSERT INTO charges VALUES(2,1222,76)');
    }finally{db.close()}
    const before=readFileSync(file);
    await open(' history');
    await expect(dialog).toContainText('срок пропущен');
    await expect(dialog).toContainText('76 токенов');
    await expect(dialog).toContainText('Нет сведений');
    await dialog.getByRole('button',{name:'Задания',exact:true}).click();
    await expect(dialog).toContainText('На паузе');
    await expect(dialog).toContainText('3600 с');
    await dialog.getByRole('button',{name:'Задание #2',exact:true}).click();
    await expect(dialog).not.toContainText('3600 с');
    await dialog.getByRole('button',{name:'Журнал запусков',exact:true}).click();
    await expect(dialog).not.toContainText('срок пропущен');
    await expect(dialog).toContainText('76 токенов');
    await dialog.getByRole('button',{name:'Календарь',exact:true}).click();
    await expect(dialog.locator('time')).toHaveCount(0);
    await dialog.getByRole('button',{name:'Все задания',exact:true}).click();
    await dialog.getByRole('button',{name:'Календарь',exact:true}).click();
    await expect(dialog.locator('time')).toHaveCount(5);
    await expect(dialog).not.toContainText('#2');
    await page.screenshot({path:info.outputPath('agenda390.png')});
    await dialog.getByRole('button',{name:'Журнал запусков',exact:true}).click();
    await expect(dialog).toContainText('срок пропущен');
    expect(await dialog.evaluate(el=>el.scrollWidth<=el.clientWidth)).toBe(true);
    await page.screenshot({path:info.outputPath('history390.png')});
    await page.keyboard.press('Escape');
    await expect(dialog).toHaveCount(0);
    await expect(draft).toHaveValue('Сохранить этот черновик');
    expect(await page.locator('.feed').innerText()).toBe(history);
    expect(readFileSync(file).equals(before)).toBe(true);
    expect(requests).toBe(0);
  });
});

for(const live of [false,true])test('only one due job runs, after permission and a new check inside the claim'+(live?' on existing llama.cpp':''),async({page},info)=>{
  test.skip(live&&!process.env.BFG_TEST_LLAMA);
  test.setTimeout(live?120000:65000);
  const calls=[];
  await withLocalModel(page,info,(messages,response)=>{
    calls.push(JSON.stringify(messages));
    response.writeHead(200,{'Content-Type':'text/event-stream'});
    response.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta:{role:'assistant',content:'Контрольный результат'},finish_reason:'stop'}],usage:{prompt_tokens:120,completion_tokens:10,total_tokens:130}})+'\n\n');
    response.end('data: [DONE]\n\n');
  },async({home,cwd,endpointUrl,ready})=>{
    await page.setViewportSize({width:390,height:844});
    const dir=resolve(home,'projects');
    const file=resolve(dir,readdirSync(dir)[0],'schedule.db');
    const env={...process.env,ZA_HOME:home,LLAMA_URL:endpointUrl};
    delete env.ZAM_TOKEN;delete env.ZA_MEMORY_TOKEN;
    const first=live?'Ответь только словом МАЯК, без инструментов и пояснений.':'first job';
    for(const task of [first,'second job','future job']){
      const result=spawnSync(process.env.BFG_TEST_BIN||'bfg',['schedule','add','--every','3600',task],{env,cwd,encoding:'utf8',input:'y\n',timeout:15000,windowsHide:true});
      expect(result.status,result.stderr).toBe(0);
    }
    const db=new DatabaseSync(file);
    try{
      db.exec('UPDATE jobs SET due=unixepoch()-5 WHERE id<3');
      const dialog=page.getByRole('dialog',{name:'Расписание',exact:true});
      const run=dialog.getByRole('button',{name:'Запустить задание #1',exact:true});
      const start=async()=>{
        await page.getByLabel('Меню',{exact:true}).click();
        await page.locator('nav button[title="/schedule"]').click();
        await expect(dialog.getByRole('button',{name:'Запустить задание #3'})).toHaveCount(0);
        await run.click();
        await expect(dialog).toHaveCount(0);
        await expect(page.locator('.answer')).toContainText('[y/N]');
        await expect(page.getByText('Нет (N)',{exact:true})).toBeFocused();
      };
      const count=()=>db.prepare('SELECT count(*) n FROM history').get().n;
      await start();
      await page.getByText('Нет (N)',{exact:true}).click();
      await ready();
      expect(count()).toBe(0);
      await start();
      db.exec('UPDATE jobs SET due=due-1 WHERE id=1');
      await page.getByText('Да (y)',{exact:true}).click();
      await expect(page.locator('.feed')).toContainText('изменил');
      await ready();
      expect(count()).toBe(0);
      expect(calls).toHaveLength(0);
      await start();
      await page.getByText('Да (y)',{exact:true}).click();
      await expect(page.locator('.feed')).toContainText('Задание 1 · done',{timeout:live?85000:15000});
      if(!live)await expect(page.locator('.feed')).toContainText('Контрольный результат');
      await ready();
      await page.getByLabel('Меню',{exact:true}).click();
      await page.locator('nav button[title="/schedule"]').click();
      await expect(dialog).toContainText('Задание #1');
      await expect(run).toHaveCount(0);
      await expect(dialog.getByRole('button',{name:'Запустить задание #2'})).toHaveCount(1);
      await page.keyboard.press('Escape');
      if(live){
        const answer=await page.locator('.feed').innerText();
        expect(answer.split('actual_at').at(-1)).toContain('МАЯК');
        expect(db.prepare('SELECT tokens FROM charges WHERE job=1').get().tokens).toBeGreaterThan(0);
      }else{
        expect(calls).toHaveLength(1);
        expect(calls[0]).toContain('first job');
        expect(calls[0]).not.toContain('second job');
      }
      expect(count()).toBe(1);
      expect(db.prepare('SELECT job,outcome FROM history').get()).toMatchObject({job:1,outcome:'done'});
    }finally{db.close()}
  },{script:true,live});
});
