import {test, expect} from '@playwright/test';
import {writeFileSync, readdirSync} from 'node:fs';
import {resolve} from 'node:path';
import {DatabaseSync} from 'node:sqlite';
import {execFileSync} from 'node:child_process';
import {withLocalModel} from './test-model.js';

for(const mode of ['work','review --pair','review --auto']){
  test('worker forecast is bound to the current plan '+mode,async({page},info)=>{
    const writing=mode==='work', selected=mode==='review --auto'?1:2;
    const expected=selected*(writing?4:2);
    let next=0,release;
    const counts=writing?8:3*selected;
    const tool=(name,args)=>({index:0,id:'case'+next,type:'function',
      function:{name,arguments:JSON.stringify(args)}});
    await withLocalModel(page,info,(messages,response)=>{
      const turn=next++;
      if(turn===counts){
        response.writeHead(200,{'Content-Type':'text/event-stream'});
        for(const [delta,finish_reason] of [[{role:'assistant',content:'Ответ готов.'},null],[{},'stop']])
          response.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
        response.end('data: [DONE]\n\n');
        return;
      }
      const path=turn<4?'a.txt':'b.txt';
      let result;
      if(writing&&turn%4===1) result=tool('edit',{path,old:'original',new:'replaced'});
      else if(writing?turn%4===3:turn%3===2)
        result=tool('finish',{status:'done',result:'peer-result',evidence:['original'],open_issues:[]});
      else result=tool('read',{path});
      if(turn!==0)return result;
      release=()=>{
        response.writeHead(200,{'Content-Type':'text/event-stream'});
        for(const [delta,finish_reason] of [[{role:'assistant',content:null},null],[{tool_calls:[result]},null],[{},'tool_calls']])
          response.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
        response.end('data: [DONE]\n\n');
      };
    },async({cwd,home,ready})=>{
      const progress=(...flags)=>execFileSync(process.env.BFG_TEST_BIN||'bfg',
        ['progress','--project',cwd,'--limit','1',...flags],
        {cwd,env:{...process.env,ZA_HOME:home},windowsHide:true,encoding:'utf8',timeout:15000});
      const report=()=>JSON.parse(progress('--json')).agents[0];
      for(const path of ['a.txt','b.txt'])writeFileSync(resolve(cwd,path),'original\n');
      await page.getByLabel('Задача',{exact:true}).fill(writing?
        '/work a.txt | b.txt | Replace original with replaced in each file':'/'+mode+' Check a.txt and b.txt');
      await page.getByLabel('Отправить',{exact:true}).click();
      await expect.poll(()=>typeof release).toBe('function');
      const live=report();
      release();
      await expect(page.locator('.feed')).toContainText('Ответ готов.');
      await ready();
      const f=report().forecast;
      expect(live.forecast).toMatchObject({selected,expected_requests:expected,settled:false,delta:null});
      expect(live.forecast.observed_requests).toBeGreaterThanOrEqual(1);
      expect(f).toMatchObject({recommended:1,selected,expected_requests:expected,observed_requests:counts,
        delta:counts-expected,settled:true,manual:mode!=='review --auto'});
      expect(progress()).toContain('Прогноз запросов исполнителей '+expected+' · факт '+counts);
      expect(JSON.stringify(f)).not.toContain('a.txt');
      expect(JSON.stringify(f)).not.toContain('peer-result');
      await page.setViewportSize({width:390,height:844});
      const field=page.getByLabel('Задача',{exact:true});
      await field.fill('Сохранить текст');
      const old=await page.locator('.feed').innerText();
      await page.getByLabel('Меню',{exact:true}).click();
      const pending=page.waitForResponse(r=>r.url().endsWith('/api/settings')).catch(()=>null);
      await page.locator('nav button[title="/progress"]').click();
      const dialog=page.getByRole('dialog',{name:'Ход работы'});
      await expect(dialog).toContainText('Прогноз запросов исполнителей '+expected+' · факт '+counts);
      const response=await pending, snapshot=await response.json();
      expect(response.request().postDataJSON().progress).toBe(true);
      expect(snapshot.agents[0].forecast).toEqual(f);
      expect(snapshot.agents).toHaveLength(selected+1);
      expect(JSON.stringify(snapshot)).not.toMatch(/a\.txt|b\.txt|original|peer-result|revision|recent|stops|fixture/);
      await expect(dialog.locator('article')).toHaveCount(selected+1);
      expect(await dialog.evaluate(el=>el.scrollWidth<=el.clientWidth)).toBe(true);
      if(writing)await page.screenshot({path:info.outputPath('progress390.png')});
      await page.keyboard.press('Escape');
      await expect(dialog).toHaveCount(0);
      await expect(field).toHaveValue('Сохранить текст');
      expect(await page.locator('.feed').innerText()).toBe(old);
      const folder=resolve(home,'projects');
      const db=new DatabaseSync(resolve(folder,readdirSync(folder)[0],'journal.db'));
      try{
        const key=writing?'work':'review';
        const p=db.prepare('SELECT seq,payload FROM events WHERE kind=?').get(key+'.planned');
        const m=db.prepare('SELECT seq FROM events WHERE kind=?').get(key+'.measured');
        const first=db.prepare("SELECT min(seq) n FROM events WHERE kind='model.request'").get().n;
        expect(p.seq).toBeLessThan(first);
        expect(m.seq).toBeGreaterThan(first);
        expect(JSON.parse(p.payload).forecast.expected_requests).toBe(expected);
        const change=db.prepare('UPDATE events SET payload=? WHERE seq=?');
        change.run(JSON.stringify({...JSON.parse(p.payload),forecast:{expected_requests:123}}),p.seq);
        expect(report().forecast).toBeUndefined();
        const legacy=JSON.parse(p.payload);
        delete legacy.forecast;
        change.run(JSON.stringify(legacy),p.seq);
        expect(report().forecast).toBeUndefined();
        expect(report()[key].requests).toBe(counts);
        change.run(p.payload,p.seq);
        db.prepare("UPDATE events SET actor='peer' WHERE seq=?").run(m.seq);
        expect(report().forecast).toBeUndefined();
        db.prepare("UPDATE events SET actor='runtime' WHERE seq=?").run(m.seq);
        db.prepare("INSERT INTO events(id,run_id,ts,actor,kind,payload,tainted,schema_v) "+
          "SELECT randomblob(16),run_id,ts,actor,kind,payload,tainted,schema_v FROM events WHERE seq=?").run(p.seq);
        const repeat=report();
        expect(repeat[key].requests).toBeNull();
        expect(repeat.forecast).toMatchObject({settled:false,delta:null,observed_requests:0});
      }finally{db.close();}
    },{script:true});
  });
}
