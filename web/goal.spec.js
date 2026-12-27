import {test, expect} from '@playwright/test';
import {withLocalModel} from './test-model.js';
import {createHash} from 'node:crypto';
import {readFileSync,writeFileSync} from 'node:fs';
import {join} from 'node:path';

for(const scenario of ['accepted','stale','missing','drift','resume']){
  test('artifact evidence '+scenario,async({page},info)=>{
    let turns=0;
    let file;
    const cmd=scenario==='missing'?'echo VERIFIED':'node write.cjs';
    const tool=(name,args)=>({index:0,id:'output'+turns,type:'function',function:{name,arguments:JSON.stringify(args)}});
    await withLocalModel(page,info,(messages,response)=>{
      turns++;
      if(turns===1)return tool('plan_update',{items:[{step:'Verify',status:'completed'}]});
      if(turns===2)return tool('bash',{cmd});
      response.writeHead(200,{'Content-Type':'text/event-stream'});
      if(turns===3 && scenario==='resume'){
        response.write(': waiting for pause\n\n');
        return;
      }
      if(scenario==='drift')writeFileSync(file,'modified');
      for(const [delta,finish_reason] of [[{role:'assistant',content:'REPORT FINISHED'},null],[{},'stop']]){
        response.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
      }
      response.end('data: [DONE]\n\n');
    },async({cwd,ready})=>{
      file=join(cwd,'report.json');
      writeFileSync(join(cwd,'write.cjs'),"require('node:fs').writeFileSync('report.json','[1]');");
      if(scenario==='stale')writeFileSync(file,'[1]');
      const send=async text=>{
        await page.getByLabel('Задача',{exact:true}).fill(text);
        await page.getByLabel('Отправить',{exact:true}).click();
        await expect(page.locator('.accepted').last()).toHaveText(text);
      };
      await send('/goal --artifacts ["report.json"] --protect ["write.cjs"] --plan ["Verify"] '+cmd+' :: Produce a report');
      await expect.poll(()=>turns).toBeGreaterThan(1);
      const feed=page.locator('.feed');
      if(scenario==='resume'){
        await expect.poll(()=>turns).toBe(3);
        await page.getByRole('button',{name:'Пауза',exact:true}).click();
        await ready();
        writeFileSync(file,'modified');
        await send('/resume');
        await page.getByLabel(/Номер задачи/).fill('1');
        await page.getByText('Ответить',{exact:true}).click();
        await expect.poll(()=>turns).toBeGreaterThan(3);
      }
      await ready();
      if(scenario==='accepted')await expect(feed).toContainText('REPORT FINISHED');
      else {
        await expect(feed).toContainText('Цель не подтверждена');
        await expect(feed).not.toContainText('REPORT FINISHED');
      }
      await send('/evidence');
      await ready();
      await expect(feed).toContainText('код 0 · '+cmd);
      if(['stale','missing'].includes(scenario))await expect(feed).toContainText('Выходные файлы не подтверждены');
      else await expect(feed).toContainText(/Файл №1 · 3 байт · BLAKE3 [0-9a-f]{64}/);
    },{script:true});
  });
}

for(const scenario of ['accepted','edit','multi_edit','bash','drift','resume']){
  test('protected goal '+scenario,async({page},info)=>{
    let turns=0;
    let file;
    const cmd='echo VERIFIED';
    const tool=(name,args)=>({index:0,id:'p'+turns,type:'function',function:{name,arguments:JSON.stringify(args)}});
    await withLocalModel(page,info,(messages,response)=>{
      turns++;
      if(turns===1)return tool('plan_update',{items:[{step:'Verify',status:'completed'}]});
      if(turns===2){
        const path='./test.txt';
        const pair={old:'original',new:'replaced'};
        if(scenario==='edit')return tool('edit',{path,...pair});
        if(scenario==='multi_edit')return tool('multi_edit',{path,edits:[pair]});
        return tool('bash',{cmd:scenario==='bash'?'echo OTHER':cmd});
      }
      if(turns===3 && scenario==='resume'){
        response.writeHead(200,{'Content-Type':'text/event-stream'});
        response.write(': waiting for pause\n\n');
        return;
      }
      if(scenario==='drift')writeFileSync(file,'modified');
      response.writeHead(200,{'Content-Type':'text/event-stream'});
      for(const [delta,finish_reason] of [[{role:'assistant',content:'TASK FINISHED'},null],[{},'stop']]){
        response.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
      }
      response.end('data: [DONE]\n\n');
    },async({cwd,ready})=>{
      file=join(cwd,'test.txt');
      writeFileSync(file,'original');
      const send=async text=>{
        await page.getByLabel('Задача',{exact:true}).fill(text);
        await page.getByLabel('Отправить',{exact:true}).click();
        await expect(page.locator('.accepted').last()).toHaveText(text);
      };
      await send('/goal --protect ["test.txt"] --plan ["Verify"] '+cmd+' :: Verify the project');
      await expect.poll(()=>turns).toBeGreaterThan(1);
      if(scenario==='resume'){
        await expect.poll(()=>turns).toBe(3);
        await page.getByRole('button',{name:'Пауза',exact:true}).click();
        await ready();
        writeFileSync(file,'modified');
        await send('/resume');
        await page.getByLabel(/Номер задачи/).fill('1');
        await page.getByText('Ответить',{exact:true}).click();
        await expect.poll(()=>turns).toBeGreaterThan(3);
      }
      await ready();
      const feed=page.locator('.feed');
      if(scenario==='accepted')await expect(feed).toContainText('TASK FINISHED');
      else {
        await expect(feed).toContainText('Цель не подтверждена');
        await expect(feed).not.toContainText('TASK FINISHED');
      }
      if(['edit','multi_edit','bash'].includes(scenario))expect(turns).toBe(2);
      expect(readFileSync(file,'utf8')).toBe(['drift','resume'].includes(scenario)?'modified':'original');
      await send('/evidence');
      await ready();
      await expect(feed).toContainText('Защищённые файлы · 1 · исходный BLAKE3');
      await expect(feed).not.toContainText('код 0 · echo OTHER');
    },{script:true});
  });
}

for(const scenario of ['verified','unknown','missing evidence','drift','wrong command','failed command','worker error']){
  test('snapshot audit '+scenario,async({page},info)=>{
    let turns=0;
    let file;
    const workers=[];
    const cmd=scenario==='failed command'?'exit 1':'echo VERIFIED';
    const tool=(name,args)=>({index:0,id:'a'+turns,type:'function',function:{name,arguments:JSON.stringify(args)}});
    await withLocalModel(page,info,(messages,response,tools)=>{
      turns++;
      if(turns===1)return tool('plan_update',{items:[{step:'Verify',status:'completed'}]});
      if(turns===2)return tool('bash',{cmd:scenario==='wrong command'?'echo OTHER':cmd});
      if(tools.some(t=>t.function.name==='finish') && !tools.some(t=>t.function.name==='plan_update')){
        workers.push({tools:tools.map(t=>t.function.name),context:JSON.stringify(messages)});
        if(scenario==='drift')writeFileSync(file,'modified');
        if(scenario==='worker error'){
          response.writeHead(400,{'Content-Type':'application/json'});
          response.end(JSON.stringify({error:{message:'unavailable'}}));
          return;
        }
        return tool('finish',{status:'done',result:scenario==='unknown'?'UNKNOWN':'PASS',
          evidence:scenario==='missing evidence'?['invented']:['original'],open_issues:[]});
      }
      response.writeHead(200,{'Content-Type':'text/event-stream'});
      for(const [delta,finish_reason] of [[{role:'assistant',content:'PARENT FINAL'},null],[{},'stop']]){
        response.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
      }
      response.end('data: [DONE]\n\n');
    },async({cwd,ready})=>{
      file=join(cwd,'test.txt');
      writeFileSync(file,'original');
      const send=async text=>{
        await page.getByLabel('Задача',{exact:true}).fill(text);
        await page.getByLabel('Отправить',{exact:true}).click();
        await expect(page.locator('.accepted').last()).toHaveText(text);
        await ready();
      };
      await send('/goal --audit ["test.txt"] --plan ["Verify"] '+cmd+' :: Verify the greeting');
      const feed=page.locator('.feed');
      const noReview=['wrong command','failed command'].includes(scenario);
      expect(workers).toHaveLength(noReview?0:1);
      if(!noReview){
        expect(workers[0].tools).toEqual(['finish']);
        expect(workers[0].context).toContain('original');
        expect(workers[0].context).toContain('Verify the greeting');
        expect(workers[0].context).not.toContain('PARENT FINAL');
        expect(workers[0].context).not.toContain('echo VERIFIED');
      }
      if(scenario==='verified')await expect(feed).toContainText('PARENT FINAL');
      else{
        await expect(feed).toContainText('Цель не подтверждена');
        await expect(feed).not.toContainText('PARENT FINAL');
      }
      const verdict=noReview?'нет заключения':scenario==='verified'?'подтверждено':scenario==='drift'?'снимок изменён':'не подтверждено';
      await page.setViewportSize({width:390,height:844});
      const draft=page.getByLabel('Задача',{exact:true});
      await draft.fill('Сохранить текст');
      // The plain streaming tail becomes HTML after the answer is complete.
      // Compare the same rendered state on either side of the modal.
      await expect(feed.locator('article.delta').last().locator('div.md')).toBeVisible();
      await expect(feed.locator('article.brief summary').last()).toBeVisible();
      const before=await feed.innerText();
      await page.getByLabel('Меню',{exact:true}).click();
      await page.locator('nav button[title="/evidence"]').click();
      const d=page.getByRole('dialog',{name:'План и проверки'});
      await expect(d).toContainText('Независимая проверка · '+verdict);
      if(scenario==='verified')await expect(d).toContainText('Критерии /goal выполнены');
      else await expect(d).not.toContainText('Критерии /goal выполнены');
      await expect(d).toContainText('выполнено · Verify');
      if(scenario==='wrong command'){
        expect(turns).toBe(2);
        expect(before).toContain('дополнительные команды');
        await expect(d).toContainText('Среди последних 100 вызовов команд и изменений не найдено.');
        await expect(d).not.toContainText('echo OTHER');
        await expect(d).not.toContainText(cmd);
      }else await expect(d).toContainText(cmd);
      await expect(d).not.toContainText('PARENT FINAL');
      await expect(d).not.toContainText('original');
      expect(await d.evaluate(node=>node.scrollWidth<=node.clientWidth)).toBe(true);
      if(scenario==='verified')await page.screenshot({path:info.outputPath('proof390.png')});
      await page.keyboard.press('Escape');
      await expect(d).toHaveCount(0);
      await expect(draft).toHaveValue('Сохранить текст');
      expect(await feed.innerText()).toBe(before);
      await send('/evidence');
      await expect(feed).toContainText('Независимая проверка · '+verdict);
    },{script:true});
  });
}

for(const scenario of ['accepted','multi_edit','unlisted','unchanged','stale','drift','wrong quote','failed command']){
  test('audit edited snapshot '+scenario,async({page},info)=>{
    let turns=0, file;
    const workers=[];
    const cmd=scenario==='failed command'?'exit 1':'echo VERIFIED';
    const tool=(name,args)=>({index:0,id:'edit'+turns,type:'function',function:{name,arguments:JSON.stringify(args)}});
    await withLocalModel(page,info,(messages,response,tools)=>{
      turns++;
      if(tools.some(t=>t.function.name==='finish') && !tools.some(t=>t.function.name==='plan_update')){
        workers.push({tools:tools.map(t=>t.function.name),context:JSON.stringify(messages)});
        if(scenario==='drift')writeFileSync(file,'modified');
        return tool('finish',{status:'done',result:'PASS',
          evidence:[scenario==='wrong quote'?'original':'replaced','other'],open_issues:[]});
      }
      const path=scenario==='unlisted'?'wrong.txt':'src.txt';
      if(turns===1)return tool('plan_update',{items:[{step:'Fix',status:'in_progress'}]});
      if(turns===2)return tool('read',{path});
      if(turns===3 && scenario!=='unchanged'){
        const pair={old:'original',new:'replaced'};
        return scenario==='multi_edit'?tool('multi_edit',{path,edits:[pair]}):tool('edit',{path,...pair});
      }
      if(turns<=4)return tool('bash',{cmd});
      if(turns===5)return tool('plan_update',{items:[{step:'Fix',status:'completed'}]});
      if(scenario==='stale')writeFileSync(file,'modified');
      response.writeHead(200,{'Content-Type':'text/event-stream'});
      for(const [delta,finish_reason] of [[{role:'assistant',content:'PARENT FINAL'},null],[{},'stop']]){
        response.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
      }
      response.end('data: [DONE]\n\n');
    },async({cwd,ready})=>{
      file=join(cwd,'src.txt');
      writeFileSync(file,'original');
      writeFileSync(join(cwd,'wrong.txt'),'original');
      writeFileSync(join(cwd,'second.txt'),'other');
      const send=async text=>{
        await page.getByLabel('Задача',{exact:true}).fill(text);
        await page.getByLabel('Отправить',{exact:true}).click();
        await expect(page.locator('.accepted').last()).toHaveText(text);
        await ready();
      };
      await send('/goal --audit-edits ["src.txt","second.txt"] --plan ["Fix"] '+cmd+' :: Change the greeting');
      const feed=page.locator('.feed');
      const noReview=['unlisted','unchanged','stale','failed command'].includes(scenario);
      expect(workers).toHaveLength(noReview?0:1);
      expect(readFileSync(join(cwd,'wrong.txt'),'utf8')).toBe('original');
      expect(readFileSync(join(cwd,'second.txt'),'utf8')).toBe('other');
      expect(readFileSync(file,'utf8')).toBe(['unlisted','unchanged'].includes(scenario)?'original':
        ['drift','stale'].includes(scenario)?'modified':'replaced');
      if(!noReview){
        expect(workers[0].tools).toEqual(['finish']);
        expect(workers[0].context).toContain('replaced');
        expect(workers[0].context).toContain('Change the greeting');
        expect(workers[0].context).not.toContain('PARENT FINAL');
        expect(workers[0].context).not.toContain('echo VERIFIED');
      }
      const success=['accepted','multi_edit'].includes(scenario);
      if(success)await expect(feed).toContainText('PARENT FINAL');
      else{
        await expect(feed).toContainText('Цель не подтверждена');
        await expect(feed).not.toContainText('PARENT FINAL');
      }
      await send('/evidence');
      const verdict=noReview?'нет заключения':success?'подтверждено':scenario==='drift'?'снимок изменён':'не подтверждено';
      await expect(feed).toContainText('Независимая проверка · '+verdict);
      await expect(feed).toContainText('Файлы для правки · 2');
    },{script:true});
  });
}

for(const scenario of ['continue','blocked','stalled','milestone','pause','correction']){
  test('continuous goal '+scenario,async({page},info)=>{
    let turns=0;
    const prompts=[];
    await withLocalModel(page,info,(messages,response)=>{
      turns++;
      prompts.push(JSON.stringify(messages));
      const call=(name,args)=>({index:0,id:'g'+turns,type:'function',function:{name,arguments:JSON.stringify(args)}});
      const plan=status=>call('plan_update',{items:[{step:'Verify',status}]});
      const reply=content=>{
        response.writeHead(200,{'Content-Type':'text/event-stream'});
        for(const [delta,finish_reason] of [[{role:'assistant',content},null],[{},'stop']])
          response.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
        response.end('data: [DONE]\n\n');
      };
      if(scenario==='milestone'){
        if(turns===1)return call('report_progress',{done:'Первый шаг',next:'Сверить результат'});
        return reply(turns===2?'Этап выполнен. Общая задача не завершена.':'RESULT VERIFIED');
      }
      if(scenario==='stalled')return reply('I have not finished.');
      if(turns===1)return plan('in_progress');
      if(scenario==='correction'){
        if(turns===2){
          response.writeHead(200,{'Content-Type':'text/event-stream'});
          response.write(': waiting for correction\n\n');
          return;
        }
        if(turns===3)return plan('in_progress');
        if(turns===4)return reply('Общая задача не завершена.');
      }
      if(scenario==='blocked'){
        if(turns===2)return call('report_progress',{done:'Checked',next:'Wait',blocked:'Missing backup'});
        if(turns===4)return call('report_progress',{done:'Verified staging',next:'Restore the backup',blocked:'Recovery unavailable'});
        return reply('Missing backup');
      }
      if(turns===2)return reply('Промежуточный отчёт. Общая задача не завершена.');
      if(scenario==='pause' && turns===3){
        response.writeHead(200,{'Content-Type':'text/event-stream'});
        response.write(': waiting for pause\n\n');
        return;
      }
      const n=turns-(scenario==='pause'?1:scenario==='correction'?2:0);
      if(n===3)return call('bash',{cmd:'echo CHECKED'});
      if(n===4)return plan('completed');
      return reply(n===5?'PROPOSED RESULT':'RESULT VERIFIED');
    },async({ready})=>{
      const send=async text=>{
        await page.getByLabel('Задача',{exact:true}).fill(text);
        await page.getByLabel('Отправить',{exact:true}).click();
      };
      await send(scenario==='milestone'||scenario==='correction'?'Inspect':'/goal Проверь результат');
      await expect.poll(()=>turns).toBeGreaterThan(1);
      if(scenario==='correction'){
        await page.getByLabel('Задача',{exact:true}).fill('/goal Проверь результат');
        await page.getByRole('checkbox',{name:'Поправка к плану'}).check();
        await page.getByRole('button',{name:'Поправить сейчас',exact:true}).click();
        await expect.poll(()=>turns).toBeGreaterThan(2);
      }
      if(scenario==='pause'){
        await expect.poll(()=>turns).toBe(3);
        await page.getByRole('button',{name:'Пауза',exact:true}).click();
        await ready();
        await send('/resume');
        await page.getByLabel(/Номер задачи/).fill('1');
        await page.getByText('Ответить',{exact:true}).click();
        await expect.poll(()=>turns).toBeGreaterThan(3);
      }
      await ready();
      const feed=page.locator('.feed');
      if(scenario==='blocked'){
        expect(turns).toBe(5);
        expect(prompts[3]).toContain('Keep the affected operation on hold');
        await expect(feed).toContainText('Missing backup');
        await send('/evidence');
        await ready();
        const evidence=feed.locator('article').filter({hasText:'Проверки · запуск'}).last();
        await expect(evidence).toContainText('Причина остановки · Модель сообщила');
        await expect(evidence).toContainText('Recovery unavailable');
        await expect(evidence).toContainText(/Ранее модель указала #\d+ · Missing backup/);
        await expect(evidence).toContainText('Предложение модели · Restore the backup');
        await page.setViewportSize({width:390,height:844});
        await page.getByLabel('Меню',{exact:true}).click();
        await page.locator('nav button[title="/evidence"]').click();
        const panel=page.getByRole('dialog',{name:'План и проверки'});
        await expect(panel.getByText(/Ранее модель указала/)).toBeVisible();
        await page.keyboard.press('Escape');
      }else if(scenario==='stalled'){
        expect(turns).toBe(3);
        await expect(feed).toContainText('Цель не подтверждена');
      }else{
        expect(turns).toBe(scenario==='milestone'?3:scenario==='pause'?7:scenario==='correction'?8:6);
        expect(prompts.at(-1)).toContain('Check your proposed final answer');
        if(scenario!=='milestone'){
          expect(prompts[scenario==='correction'?4:2]).toContain('Continue the next unfinished step');
          expect(prompts.at(-1)).toContain('CHECKED');
        }
        await expect(feed).toContainText('RESULT VERIFIED');
        await expect(feed).not.toContainText('PROPOSED RESULT');
      }
    },{script:true});
  });
}

for(const scenario of ['independent work','many milestones']){
  test('continuous goal after '+scenario,async({page},info)=>{
    const prompts=[];
    let turns=0;
    const independent=scenario==='independent work';
    await withLocalModel(page,info,(messages,response)=>{
      const n=++turns;
      prompts.push(JSON.stringify(messages));
      const tool=(name,args)=>({index:0,id:'p'+n,type:'function',function:{name,arguments:JSON.stringify(args)}});
      const plan=(done,total)=>tool('plan_update',{items:Array.from({length:total},(_,i)=>({
        step:'Step '+i,status:i<done?'completed':'pending'
      }))});
      if(independent){
        if(n===1)return plan(1,2);
        if(n===2)return tool('report_progress',{done:'Stage A',next:'Check B separately',blocked:'Offline dependency'});
        if(n===4)return tool('bash',{cmd:'echo INDEPENDENT_CHECK'});
        if(n===5)return tool('report_progress',{done:'Dependency verified',next:'Finish stage B'});
        if(n===6)return plan(2,2);
      }else if(n%2===1&&n<=13)return plan((n-1)/2,6);
      const content=n===(independent?8:14)?'ALL STAGES FINISHED':'PREMATURE REPORT';
      response.writeHead(200,{'Content-Type':'text/event-stream'});
      for(const [delta,finish_reason] of [[{role:'assistant',content},null],[{},'stop']])
        response.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
      response.end('data: [DONE]\n\n');
    },async({ready})=>{
      const input=page.getByLabel('Задача',{exact:true});
      await input.fill(independent?'/goal Check all stages':'Check all stages');
      await input.press('Enter');
      await expect(page.locator('.feed')).toContainText('ALL STAGES FINISHED',{timeout:15000});
      await ready();
      expect(turns).toBe(independent?8:14);
      if(independent){
        expect(prompts[3]).toContain('Keep the affected operation on hold');
        expect(prompts[7]).toContain('INDEPENDENT_CHECK');
      }
      await expect(page.locator('.feed')).not.toContainText('PREMATURE REPORT');
    },{script:true});
  });
}

for(const scenario of ['advance','repeat','failed','bookkeeping','blocked']){
  test('work inside a single open step: '+scenario,async({page},info)=>{
    let turns=0;
    await withLocalModel(page,info,(messages,response)=>{
      const n=++turns;
      const call=(name,args)=>({index:0,id:'step'+n,type:'function',function:{name,arguments:JSON.stringify(args)}});
      const plan=status=>call('plan_update',{items:[{step:'Inspect all inputs',status}]});
      const read=path=>call('read',{path});
      if(n===1)return plan('in_progress');
      if(n===2)return read('a.txt');
      if(n===4){
        if(scenario==='failed')return read('missing.txt');
        if(scenario==='repeat')return read('a.txt');
        if(scenario==='bookkeeping')return plan('in_progress');
        return read('b.txt');
      }
      if(n===5)return call('report_progress',{done:'Stage two',next:'Check remaining files',
        ...(scenario==='blocked'?{blocked:'Requires a decision'}:{})});
      if(scenario==='advance'&&n===7)return read('c.txt');
      if(scenario==='advance'&&n===9)return plan('completed');
      const content=n===11?'COMPLETE RESULT':'Intermediate report '+n;
      response.writeHead(200,{'Content-Type':'text/event-stream'});
      for(const [delta,finish_reason] of [[{role:'assistant',content},null],[{},'stop']])
        response.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
      response.end('data: [DONE]\n\n');
    },async({cwd,ready})=>{
      for(const f of ['a','b','c'])writeFileSync(join(cwd,f+'.txt'),f);
      const input=page.getByLabel('Задача',{exact:true});
      await input.fill('Проверь все файлы');
      await input.press('Enter');
      await expect.poll(()=>turns).toBeGreaterThan(1);
      await ready();
      const feed=page.locator('.feed');
      if(scenario==='advance'){
        // After the plan closes the milestone still gets a final goal review.
        expect(turns).toBe(11);
        await expect(feed).toContainText('COMPLETE RESULT');
        await expect(feed).not.toContainText('План не завершён');
      }else{
        expect(turns).toBe(scenario==='blocked'?7:6);
        await expect(feed).toContainText('План не завершён');
        await expect(feed).toContainText('Осталось по плану');
        await expect(feed).toContainText('Inspect all inputs');
        await expect(feed).toContainText('Intermediate report '+turns);
      }
      await expect(feed).not.toContainText('Не удалось продолжить задачу');
    },{script:true});
  });
}

for(const scenario of ['retry','stalled','removed','plan']){
  test('ordinary plan before the final answer: '+scenario,async({page},info)=>{
    let turns=0;
    let reminded=false;
    await withLocalModel(page,info,(messages,response)=>{
      turns++;
      const plan=(step,status)=>({index:0,id:'p'+turns,type:'function',function:{
        name:'plan_update',arguments:JSON.stringify({items:[{step,status}]})}});
      if(turns===1)return plan('Inspect','in_progress');
      if(turns===3){
        reminded=JSON.stringify(messages).includes('Continue the open plan');
        if(scenario==='retry')return plan('Inspect','completed');
        if(scenario==='removed')return plan('Other','completed');
      }
      const content=turns===2?'EARLY ANSWER':'FINAL ANSWER';
      response.writeHead(200,{'Content-Type':'text/event-stream'});
      for(const [delta,finish_reason] of [[{role:'assistant',content},null],[{},'stop']]){
        response.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
      }
      response.end('data: [DONE]\n\n');
    },async({ready})=>{
      const send=async text=>{
        await page.getByLabel('Задача',{exact:true}).fill(text);
        await page.getByLabel('Отправить',{exact:true}).click();
        await expect(page.locator('.accepted').last()).toHaveText(text);
      };
      if(scenario==='plan'){
        await send('/mode plan');
        await ready();
      }
      await send('Inspect');
      await expect.poll(()=>turns).toBeGreaterThan(1);
      await ready();
      const feed=page.locator('.feed');
      if(scenario==='plan'){
        await expect(feed).toContainText('EARLY ANSWER');
        expect(turns).toBe(2);
        return;
      }
      expect(reminded).toBe(true);
      await expect(feed).not.toContainText('EARLY ANSWER');
      if(scenario==='retry'){
        await expect(feed).toContainText('FINAL ANSWER');
        expect(turns).toBe(4);
      }else{
        await expect(feed).not.toContainText('FINAL ANSWER');
        await expect(feed).toContainText('1 of 1 steps remain open');
        await expect(feed).not.toContainText('Не удалось продолжить задачу');
        if(scenario==='removed')await expect(feed).toContainText('omitted unfinished steps');
        expect(turns).toBe(scenario==='stalled'?3:4);
      }
    },{script:true});
  });
}

for(const scenario of ['accepted','different','failed','unfinished','drift','denied','resume','resumeDrift']){
  test('goal requires the exact check and a complete plan: '+scenario,async({page},info)=>{
    const cmd=['failed','denied'].includes(scenario)?'exit 7':'echo VERIFIED';
    let count=0;
    const resume=scenario.startsWith('resume');
    let interrupted=false;
    const tool=(name,args)=>({index:0,id:'call'+count,type:'function',function:{name,arguments:JSON.stringify(args)}});
    const plan=status=>tool('plan_update',{items:[{step:'Verify',status}]});
    await withLocalModel(page,info,(messages,response)=>{
      count++;
      if(count===1)return plan('in_progress');
      if(count===2)return tool('bash',{cmd:scenario==='different'?'echo OTHER':cmd});
      if(count===3 && resume){
        response.writeHead(200,{'Content-Type':'text/event-stream'});
        response.write(': waiting for pause\n\n');
        response.on('close',()=>{interrupted=true;});
        return;
      }
      if(count===(resume?4:3) && scenario!=='unfinished'){
        if(scenario==='resumeDrift')return tool('plan_update',{items:[{step:'Other',status:'completed'}]});
        return plan('completed');
      }
      const delta={role:'assistant',content:'TASK FINISHED'};
      response.writeHead(200,{'Content-Type':'text/event-stream'});
      for(const [part,reason] of [[delta,null],[{},'stop']]){
        response.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta:part,finish_reason:reason}]})+'\n\n');
      }
      response.end('data: [DONE]\n\n');
    },async({ready})=>{
      const send=async text=>{
        await page.getByLabel('Задача',{exact:true}).fill(text);
        await page.getByLabel('Отправить',{exact:true}).click();
        await expect(page.locator('.accepted').last()).toHaveText(text);
      };
      if(scenario==='denied'){
        await send('/mode ask');
        await ready();
      }
      const approval=scenario==='accepted'||resume?'--plan ["Verify"] ':scenario==='drift'?'--plan ["Review","Verify"] ':'';
      await send('/goal '+approval+cmd+' :: Verify the project');
      await expect.poll(()=>count).toBeGreaterThan(0);
      if(resume){
        await expect.poll(()=>count).toBe(3);
        await page.getByRole('button',{name:'Пауза',exact:true}).click();
        await expect.poll(()=>interrupted).toBe(true);
        await ready();
        await send('/resume');
        await page.getByLabel(/Номер задачи/).fill('1');
        await page.getByText('Ответить',{exact:true}).click();
        await expect.poll(()=>count).toBeGreaterThan(3);
      }else if(scenario==='denied') {
        await page.getByText('Нет (N)',{exact:true}).click();
      }else if(scenario==='failed') {
        // Commands classified as unknown always require the normal approval.
        const approve=page.getByText('Да (y)',{exact:true});
        await expect.poll(async()=>count>2 || await approve.isVisible()).toBe(true);
        if(await approve.isVisible())await approve.click();
      }
      await ready();
      const feed=page.locator('.feed');
      if(scenario==='accepted'||scenario==='resume'){
        await expect(feed).toContainText('TASK FINISHED');
        expect(count).toBe(resume?5:4);
        const command=page.locator('.tool').filter({hasText:'bash · Завершено'});
        await command.locator('summary').click();
        await expect(command).toContainText('Код выхода 0');
        await expect(command).toContainText('echo VERIFIED');
        await expect(page.locator('.plan').first()).toContainText('В работе · Verify');
        await expect(page.locator('.plan').last()).toContainText('Выполнено · Verify');
        await page.locator('.plan').last().getByRole('button',{name:'Проверки запуска'}).click();
        const checks=page.getByRole('dialog',{name:'План и проверки'});
        await expect(checks).toContainText('Утверждённый план совпадает');
        await expect(checks).toContainText('Критерии /goal выполнены');
        await expect(checks).toContainText('Выбранная задача');
        await page.keyboard.press('Escape');
        await expect(checks).toHaveCount(0);
        await ready();
      }else{
        await expect(feed).not.toContainText('TASK FINISHED');
        await expect(feed).toContainText('Цель не подтверждена');
        expect(count).toBeLessThanOrEqual(6);
      }
      await send('/evidence');
      await ready();
      const evidence=feed.locator('article').filter({hasText:'План · версия'}).last();
      await expect(evidence).toContainText(scenario==='unfinished'?'0/1':'1/1');
      if(scenario!=='denied') await expect(evidence).toContainText(scenario==='different'?'echo OTHER':cmd);
      if(scenario==='accepted'||scenario==='resume'){
        await expect(evidence).toContainText('код 0 · echo VERIFIED');
        await expect(evidence).toContainText('Утверждённый план совпадает');
        await expect(evidence).toContainText(createHash('sha256').update('["Verify"]').digest('hex'));
      }
      if(scenario==='drift'||scenario==='resumeDrift')await expect(evidence).toContainText('Утверждённый план отличается');
      if(scenario==='failed')await expect(evidence).toContainText('код 7 · exit 7');
      if(scenario==='denied')await expect(evidence).not.toContainText('код 7');
    },{script:true});
  });
}
