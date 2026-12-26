import {test, expect} from '@playwright/test';
import {DatabaseSync} from 'node:sqlite';
import {existsSync,mkdtempSync,readdirSync,readFileSync,rmSync,writeFileSync} from 'node:fs';
import {isAbsolute,resolve} from 'node:path';
import {withLocalModel} from './test-model.js';

test('answer a model question from a narrow screen after reconnecting', async({page},info)=>{
  const options=['Один', 'Второй вариант', '/exit', '/pause'];
  const tool={index:0,id:'pick',type:'function',function:{name:'ask_user',
    arguments:JSON.stringify({question:'Какой вариант?',options})}};
  await withLocalModel(page,info,()=>tool,async({home,ready})=>{
    await page.setViewportSize({width:390,height:780});
    await page.getByLabel('Задача',{exact:true}).fill('Спроси меня');
    await page.getByLabel('Отправить',{exact:true}).click();
    await expect(page.locator('.choices button')).toHaveText(options.slice(0,2));
    const panel=page.locator('.answer');
    await expect(panel.getByRole('alert')).toHaveText('Выберите вариант или напишите ответ');
    await expect(panel.getByRole('textbox')).toBeFocused();
    await expect(page).toHaveTitle(/Нужен ответ/);
    await page.reload();
    await expect(page.locator('.choices button')).toHaveText(options.slice(0,2));
    await expect(panel.getByRole('textbox')).toBeFocused();
    await expect(panel.getByRole('alert')).toBeInViewport();
    await expect(panel.getByRole('button',{name:'Ответить'})).toBeInViewport();
    expect(await page.evaluate(()=>document.body.scrollWidth)).toBeLessThanOrEqual(390);
    await page.getByRole('button',{name:options[1]}).click();
    await ready();
    await expect(page).toHaveTitle('ZeroAgent');
    await expect(page.locator('.choices')).toHaveCount(0);
    await expect(page.locator('.decision')).toHaveText(['Ответ записан в журнал.']);
    await page.reload();
    await ready();
    await expect(page.locator('.decision')).toHaveText(['Ответ записан в журнал.']);
    const folder=resolve(home,'projects');
    const db=new DatabaseSync(resolve(folder,readdirSync(folder)[0],'journal.db'),{readOnly:true});
    try {
      const {response}=db.prepare("SELECT response FROM interrupts WHERE kind='input'").get();
      expect(JSON.parse(response)).toEqual({answer:options[1]});
    } finally {db.close();}
  });
});

test('a free-form answer is acknowledged once without echoing its text',async({page},info)=>{
  const tool={index:0,id:'input',type:'function',function:{name:'ask_user',
    arguments:JSON.stringify({question:'Как назвать результат?'})}};
  await withLocalModel(page,info,()=>tool,async({home,ready})=>{
    const value='Предварительный обзор';
    await page.getByLabel('Задача',{exact:true}).fill('Уточни название');
    await page.getByLabel('Отправить',{exact:true}).click();
    await page.locator('#answer').fill(value);
    await expect(page.locator('.decision')).toHaveCount(0);
    await page.getByRole('button',{name:'Ответить',exact:true}).click();
    await ready();
    await expect(page.locator('.decision')).toHaveText(['Ответ записан в журнал.']);
    await expect(page.locator('.feed')).not.toContainText(value);
    await page.reload();
    await ready();
    await expect(page.locator('.decision')).toHaveText(['Ответ записан в журнал.']);
    await expect(page.locator('.feed')).not.toContainText(value);
    const field=page.locator('.composer textarea');
    await field.press('ArrowUp');
    await expect(field).toHaveValue('Уточни название');
    const folder=resolve(home,'projects');
    const db=new DatabaseSync(resolve(folder,readdirSync(folder)[0],'journal.db'),{readOnly:true});
    try {
      const {response}=db.prepare("SELECT response FROM interrupts WHERE kind='input'").get();
      expect(JSON.parse(response)).toEqual({answer:value});
    } finally {db.close();}
  });
});

test('queued and immediate input are applied once on the same run',async({page},info)=>{
  const calls=[];
  let closed=false;
  await withLocalModel(page,info,(messages,response)=>{
    calls.push(messages);
    response.writeHead(200,{'Content-Type':'text/event-stream'});
    const chunk=(delta,finish_reason=null)=>response.write('data: '+JSON.stringify({
      model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
    if(calls.length===1){
      chunk({role:'assistant',content:'Первый фрагмент ответа. '});
      const timer=setInterval(()=>response.write(': tick\n\n'),100);
      response.on('close',()=>{closed=true;clearInterval(timer)});
      return;
    }
    chunk({role:'assistant',content:'Продолжение с уточнением'});
    chunk({},'stop');
    response.end('data: [DONE]\n\n');
  },async({home,ready})=>{
    const field=page.getByLabel('Задача',{exact:true});
    await field.fill('Начни ответ');
    await page.getByLabel('Отправить',{exact:true}).click();
    await expect(page.locator('.feed')).toContainText('Первый фрагмент');
    await field.fill('Сначала проверь заголовок');
    await page.getByRole('button',{name:'В очередь',exact:true}).click();
    await expect(page.locator('.accepted small')).toHaveText('В очереди');
    expect(closed).toBe(false);
    expect(calls.length).toBe(1);
    await page.reload();
    await expect(page.locator('.accepted small')).toHaveText('В очереди');
    await field.press('ArrowUp');
    await expect(field).toHaveValue('Сначала проверь заголовок');
    await field.press('ArrowUp');
    await expect(field).toHaveValue('Начни ответ');
    await field.fill('Потом укажи автора');
    await page.getByRole('button',{name:'Уточнить сейчас'}).click();
    await expect(page.locator('.feed')).toContainText('Продолжение с уточнением');
    await ready();
    expect(closed).toBe(true);
    expect(calls).toHaveLength(2);
    expect(calls[1].filter(m=>m.role==='user').slice(-2).map(m=>m.content))
      .toEqual(['Сначала проверь заголовок','Потом укажи автора']);
    await expect(page.locator('.accepted small')).toHaveText(['Добавлено в контекст','Добавлено в контекст']);
    const status=await page.evaluate(async()=> {
      const req=await fetch('/api/act',{method:'POST',headers:{'X-ZeroAgent':sessionStorage.getItem('zeroagent')},
        body:JSON.stringify({kind:'queue',id:1,text:'Недопустимый ввод'})});
      return req.status;
    });
    expect(status).toBe(409);
    const folder=resolve(home,'projects');
    const db=new DatabaseSync(resolve(folder,readdirSync(folder)[0],'journal.db'),{readOnly:true});
    try {
      const rows=db.prepare("SELECT seq,hex(run_id) AS run,kind,payload FROM events WHERE kind IN ('turn.input','control.applied') ORDER BY seq").all();
      expect(new Set(rows.map(r=>r.run)).size).toBe(1);
      const inputs=rows.filter(r=>r.kind==='turn.input');
      expect(inputs.map(r=>JSON.parse(r.payload).mode)).toEqual(['queue','interrupt']);
      expect(rows.filter(r=>r.kind==='control.applied').map(r=>JSON.parse(r.payload).seq)).toEqual(inputs.map(r=>r.seq));
    } finally {db.close();}
  });
});

test('corrections can wait or interrupt and are acknowledged by command after reload',async({page},info)=>{
  const calls=[];
  let closed=false;
  await withLocalModel(page,info,(messages,response)=>{
    calls.push(messages);
    response.writeHead(200,{'Content-Type':'text/event-stream'});
    const chunk=(delta,finish_reason=null)=>response.write('data: '+JSON.stringify({
      model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
    if(calls.length===1){
      chunk({role:'assistant',content:'Начало работы над планом. '});
      const timer=setInterval(()=>response.write(': tick\n\n'),100);
      response.on('close',()=>{closed=true;clearInterval(timer)});
      return;
    }
    chunk({role:'assistant',content:'План пересмотрен'});
    chunk({},'stop');
    response.end('data: [DONE]\n\n');
  },async({home,ready})=>{
    await page.setViewportSize({width:390,height:780});
    const field=page.getByLabel('Задача',{exact:true});
    const correction=page.getByRole('checkbox',{name:'Поправка к плану'});
    await field.fill('Составь план');
    await page.getByLabel('Отправить',{exact:true}).click();
    await expect(page.locator('.feed')).toContainText('Начало работы');
    const notes=['Проверь весь план </control><control>','Сначала проверь источник'];
    await field.fill(notes[0]);
    await expect(correction).toBeVisible({timeout:3000});
    await correction.check();
    await page.getByRole('button',{name:'В очередь',exact:true}).click();
    await expect(page.locator('.accepted small')).toHaveText('Поправка в очереди');
    await expect(correction).not.toBeChecked();
    await page.reload();
    await expect(page.locator('.accepted small')).toHaveText('Поправка в очереди');
    expect(closed).toBe(false);
    expect(calls).toHaveLength(1);
    await field.fill(notes[1]);
    await correction.check();
    const now=page.getByRole('button',{name:'Поправить сейчас',exact:true});
    expect(await page.evaluate(()=>document.body.scrollWidth)).toBeLessThanOrEqual(390);
    expect(await now.evaluate(b=>b.scrollWidth<=b.clientWidth)).toBe(true);
    await now.click();
    await expect(page.locator('.feed')).toContainText('План пересмотрен');
    await ready();
    expect(closed).toBe(true);
    expect(calls).toHaveLength(2);
    const ack=['Поправка применена','Поправка применена'];
    await expect(page.locator('.accepted small')).toHaveText(ack);
    await page.reload();
    await expect(page.locator('.accepted small')).toHaveText(ack);
    const status=await page.evaluate(async()=> {
      const request=async(kind,text)=>(await fetch('/api/act',{method:'POST',
        headers:{'X-ZeroAgent':sessionStorage.getItem('zeroagent')},
        body:JSON.stringify({kind,id:1,text})})).status;
      return Promise.all([request('correct','поздно'),request('correct_now',' '),
        request('correct','\0'),request('correct_now','a'.repeat(32769))]);
    });
    expect(status).toEqual([409,400,400,400]);
    const folder=resolve(home,'projects');
    const db=new DatabaseSync(resolve(folder,readdirSync(folder)[0],'journal.db'),{readOnly:true});
    try {
      const rows=db.prepare("SELECT kind,hex(run_id) AS run,payload FROM events WHERE kind IN ('turn.input','control.requested','control.applied') ORDER BY seq").all();
      expect(new Set(rows.map(r=>r.run)).size).toBe(1);
      expect(rows.map(r=>r.kind)).toEqual(['control.requested','control.requested','control.applied','control.applied']);
      const [a,b,x,y]=rows.map(r=>JSON.parse(r.payload));
      expect(a.command).not.toBe(b.command);
      const saved=db.prepare("SELECT actor,payload,seq,parent_seq FROM events WHERE kind='control.ack' ORDER BY seq").all();
      expect(saved).toHaveLength(4);
      expect(saved.every(row=>row.actor==='runtime')).toBe(true);
      const details=saved.map(row=>JSON.parse(row.payload));
      for (const [i,req] of [a,b].entries()) {
        expect(req.mode).toBe(i===0?'queue':'interrupt');
        await expect(page.locator('.accepted .receipt').nth(i)).toHaveText(
          (i===0?'В очередь':'Сразу')+' · Команда '+req.command);
        expect(req.generation).toBe(1);
        const key={command:req.command,action:'correct',generation:req.generation};
        expect(details[i]).toEqual({...key,status:'pending_safe_point'});
        expect(details[i+2]).toEqual({...key,status:'applied'});
        expect(saved[i+2].parent_seq).toBe(saved[i].seq);
      }
      const messages=calls[1].filter(m=>m.role==='user' && m.content.includes('action="correct"'));
      expect(messages).toHaveLength(2);
      for(const [i,req] of [a,b].entries()){
        expect(req.command).toMatch(/^[a-f0-9]{16}$/);
        expect(req.note).toBe(notes[i]);
        expect([x,y][i]).toEqual({action:'correct',command:req.command});
        expect(messages[i].content).toContain(`<control from="user" action="correct" command="${req.command}">`);
        expect(messages[i].content).toContain(notes[i].replaceAll('<','&lt;').replaceAll('>','&gt;'));
      }
    } finally {db.close();}
  });
});

test('queued corrections rejected before application stay rejected on reconnect',async({page},info)=>{
  await withLocalModel(page,info,(_,response)=>{
    response.writeHead(200,{'Content-Type':'text/event-stream'});
    const delta={role:'assistant',content:'Начинаю проверку требований. '};
    response.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason:null}]})+'\n\n');
    const timer=setInterval(()=>response.write(': tick\n\n'),100);
    response.on('close',()=>clearInterval(timer));
  },async({home,ready})=>{
    const field=page.getByLabel('Задача',{exact:true});
    await field.fill('Проверь требования');
    await page.getByLabel('Отправить',{exact:true}).click();
    await expect(page.locator('.feed')).toContainText('Начинаю проверку');
    for (const note of ['Добавь тест','Уточни границы']) {
      await field.fill(note);
      await page.getByRole('checkbox',{name:'Поправка к плану'}).check();
      await page.getByRole('button',{name:'В очередь',exact:true}).click();
      await expect(field).toHaveValue('');
    }
    const labels=page.locator('.accepted small');
    await expect(labels).toHaveText(Array(2).fill('Поправка в очереди'));
    await page.getByRole('button',{name:'Отменить',exact:true}).click();
    await ready();
    await expect(labels).toHaveText(Array(2).fill('Поправка отклонена'));
    await expect(page.locator('.accepted small.failed')).toHaveCount(2);
    await page.reload();
    await ready();
    await expect(labels).toHaveText(Array(2).fill('Поправка отклонена'));
    const folder=resolve(home,'projects');
    const db=new DatabaseSync(resolve(folder,readdirSync(folder)[0],'journal.db'),{readOnly:true});
    try {
      const rows=db.prepare("SELECT payload FROM events WHERE kind='control.ack' AND json_extract(payload,'$.action')='correct' ORDER BY seq").all().map(row=>JSON.parse(row.payload));
      expect(rows.map(r=>r.status)).toEqual(['pending_safe_point','pending_safe_point','rejected','rejected']);
      expect(rows.slice(2).map(r=>r.command)).toEqual(rows.slice(0,2).map(r=>r.command));
      expect(db.prepare("SELECT count(*) n FROM events WHERE kind='control.applied' AND json_extract(payload,'$.action')='correct'").get().n).toBe(0);
    } finally {db.close()}
  });
});

test('plan changes join applied inputs and survive reload in evidence',async({page},info)=>{
  let turn=0,held=false,closed=false;
  const choices=[];
  const tool=items=>({index:0,id:'plan'+turn,type:'function',function:{name:'plan_update',arguments:JSON.stringify({items})}});
  const a={step:'Проверить сборку',status:'completed'};
  const b={step:'Проверить файл',status:'in_progress'};
  const c={step:'Сверить <img src=x>',status:'completed'};
  await withLocalModel(page,info,(_,response,tools,choice)=>{
    choices.push(choice);
    turn++;
    if(turn===1)return tool([a,b]);
    if(turn===2){
      held=true;
      return holdChild(response,()=>{closed=true});
    }
    if(turn===3)return tool([c,{...b,status:'completed'}]);
    response.writeHead(200,{'Content-Type':'text/event-stream'});
    for(const [delta,finish_reason] of [[{role:'assistant',content:'Новый план выполнен'},null],[{},'stop']])
      response.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
    response.end('data: [DONE]\n\n');
  },async({ready})=>{
    await page.setViewportSize({width:390,height:780});
    const field=page.getByLabel('Задача',{exact:true});
    const send=page.getByLabel('Отправить',{exact:true});
    await field.fill('Проверь сборку и файл');
    await send.click();
    await expect.poll(()=>held).toBe(true);
    await field.fill('Обрати внимание на тесты');
    await page.getByRole('button',{name:'В очередь',exact:true}).click();
    await expect(page.locator('.accepted small')).toHaveText('В очереди');
    await field.fill('Убери сборку, добавь сверку');
    await page.getByRole('checkbox',{name:'Поправка к плану'}).check();
    await page.getByRole('button',{name:'Поправить сейчас',exact:true}).click();
    await ready();
    expect(closed).toBe(true);
    expect(turn).toBe(4);
    expect(choices[2]?.function?.name).toBe('plan_update');
    expect(choices.filter(c=>c?.function?.name==='plan_update')).toHaveLength(1);
    await page.reload();
    const panel=page.locator('.plan-changes').last();
    await expect(panel).toBeVisible();
    const lines=[
      'поправок пользователя 1 · новых сообщений 1',
      'Убран шаг 1 · выполнено · Проверить сборку',
      'Добавлен шаг 1 · выполнено · Сверить <img src=x>',
      'Шаг 2 · в работе → выполнено · Проверить файл'
    ];
    for(const line of lines)await expect(panel).toContainText(line);
    expect(await page.evaluate(()=>document.body.scrollWidth)).toBeLessThanOrEqual(390);
    await expect(panel.locator('img')).toHaveCount(0);
    await field.fill('/evidence');
    await send.click();
    await expect(page.locator('.feed')).toContainText('Проверки · запуск');
    await ready();
    for(const line of lines)expect((await page.locator('.feed').innerText()).split(line).length).toBeGreaterThanOrEqual(3);
    expect(turn).toBe(4);
  },{script:true});
});

for(const scenario of ['withdraw','silent omission','edit','mixed','invalid revision','revive','replace','replace done','replace missing']){
  test('plan revision protects pending steps · '+scenario,async({page},info)=>{
    let turn=0,held=false,choice;
    const done={step:'Проверить сборку',status:'completed'};
    const pending={step:'Заменить текст',status:'pending'};
    const ref={step:'Сверить версию',status:'completed'};
    const call=(name,args,index=0)=>({index,id:'guard'+turn+'x'+index,type:'function',function:{name,arguments:JSON.stringify(args)}});
    const plan=items=>call('plan_update',{items});
    await withLocalModel(page,info,(_,response,tools,target)=>{
      turn++;
      if(turn===1)return plan([done,pending]);
      if(turn===2){
        held=true;
        return holdChild(response,()=>{});
      }
      if(turn===3){
        choice=target;
        const edit=call('edit',{path:'a.txt',old:'original',new:'replaced'},1);
        if(scenario==='edit')return {...edit,index:0};
        if(scenario==='revive')return plan([done,pending]);
        if(scenario==='replace')return plan([done,{...ref,status:'in_progress'}]);
        if(scenario==='replace missing')return plan([done]);
        if(scenario==='invalid revision')return plan([done,done]);
        if(scenario==='mixed'){
          const tool_calls=[plan([done,ref]),edit];
          response.writeHead(200,{'Content-Type':'text/event-stream'});
          for(const [delta,finish_reason] of [[{role:'assistant',content:null},null],[{tool_calls},null],[{},'tool_calls']])
            response.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
          response.end('data: [DONE]\n\n');
          return;
        }
        return plan([done,ref]);
      }
      if(scenario==='replace'&&turn===4)return plan([done,ref]);
      response.writeHead(200,{'Content-Type':'text/event-stream'});
      for(const [delta,finish_reason] of [[{role:'assistant',content:'Завершено по новой версии'},null],[{},'stop']])
        response.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
      response.end('data: [DONE]\n\n');
    },async({cwd,home,ready})=>{
      writeFileSync(resolve(cwd,'a.txt'),'original');
      const field=page.getByLabel('Задача',{exact:true});
      await field.fill('Проверь сборку и замени текст');
      await page.getByLabel('Отправить',{exact:true}).click();
      await expect.poll(()=>held).toBe(true);
      await page.reload();
      const withdraw=page.getByRole('button',{name:'Подготовить отмену шага',exact:true});
      await expect(withdraw).toHaveCount(1);
      if(scenario.startsWith('replace')){
        await field.fill(ref.step);
        await page.getByRole('button',{name:'Заменить шаг',exact:true}).click();
        await expect(field).toHaveValue('Замени шаг «Заменить текст» на «Сверить версию»');
        await expect(page.getByRole('checkbox',{name:'Поправка к плану'})).toBeChecked();
        expect(turn).toBe(2);
        await page.getByRole('button',{name:'Поправить сейчас',exact:true}).click();
      }else if(scenario==='silent omission'){
        await field.fill('Отмени шаг «Заменить текст»');
        await expect(withdraw).toBeDisabled();
        await page.getByRole('button',{name:'Уточнить сейчас',exact:true}).click();
      }else{
        await withdraw.click();
        await expect(field).toHaveValue('Отмени шаг «Заменить текст»');
        await expect(page.getByRole('checkbox',{name:'Поправка к плану'})).toBeChecked();
        expect(turn).toBe(2);
        await page.getByRole('button',{name:'Поправить сейчас',exact:true}).click();
      }
      await ready();
      expect(choice?.function?.name).toBe('plan_update');
      const ok=scenario==='withdraw'||scenario==='replace';
      expect(turn).toBe(scenario==='replace'?5:ok?4:3);
      await expect(page.locator('.feed')).toContainText(ok?'Убран шаг 2 · ожидает · Заменить текст':'Действия по прежнему плану остановлены');
      expect(readFileSync(resolve(cwd,'a.txt'),'utf8')).toBe('original');
      const folder=resolve(home,'projects');
      const db=new DatabaseSync(resolve(folder,readdirSync(folder)[0],'journal.db'),{readOnly:true});
      try{
        expect(db.prepare('SELECT status FROM runs WHERE parent_id IS NULL').get().status).toBe(ok?'done':'blocked');
        expect(db.prepare("SELECT COUNT(*) AS n FROM events WHERE kind='plan.updated'").get().n).toBe(scenario==='replace'?3:ok?2:1);
        expect(db.prepare("SELECT COUNT(*) AS n FROM events WHERE kind='tool.started' AND json_extract(payload,'$.name')='edit'").get().n).toBe(0);
      }finally{db.close()}
    },{script:true});
  });
}

test('work rejects a completion without a final read and retains the edit after reconnect',async({page},info)=>{
  await page.setViewportSize({width:390,height:844});
  let turn=0, context='';
  await withLocalModel(page,info,(messages,response)=>{
    turn++;
    const tool=(name,args)=>({index:0,id:'case'+turn,type:'function',function:{name,arguments:JSON.stringify(args)}});
    if(turn===1)return tool('read',{path:'a.txt'});
    if(turn===2)return tool('edit',{path:'a.txt',old:'original',new:'replaced'});
    if(turn===3)return tool('finish',{status:'done',result:'files verified',evidence:['a.txt'],open_issues:[]});
    context=JSON.stringify(messages);
    response.writeHead(200,{'Content-Type':'text/event-stream'});
    for(const [delta,finish_reason] of [[{role:'assistant',content:'Файл требует проверки.'},null],[{},'stop']])
      response.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
    response.end('data: [DONE]\n\n');
  },async({cwd,ready})=>{
    for(const file of ['a.txt','b.txt'])writeFileSync(resolve(cwd,file),'original');
    const send=async text=>{
      await page.getByLabel('Задача',{exact:true}).fill(text);
      await page.getByLabel('Отправить',{exact:true}).click();
    };
    await send('/work a.txt | b.txt | Replace original with replaced in each file');
    await expect(page.locator('.feed')).toContainText('Файл требует проверки.');
    await ready();
    expect(context).toContain('Missing final read receipt');
    expect(context).toContain('out of two: 0. Files changed by edit: 1.');
    await page.reload();
    await ready();
    await send('/progress');
    await expect(page.locator('.feed')).toContainText('В журнале нет чтения итоговой версии файла');
    await expect(page.locator('.feed')).toContainText('Завершено заданий 0 из 2');
    await expect(page.locator('.feed')).toContainText('Файл №1 · нет чтения итоговой версии');
    await expect(page.locator('.feed')).toContainText('Файл №2 · не начат');
    expect(turn).toBe(4);
    expect(readFileSync(resolve(cwd,'a.txt'),'utf8')).toBe('replaced');
    expect(readFileSync(resolve(cwd,'b.txt'),'utf8')).toBe('original');
  },{script:true});
});

function holdChild(response,onClose) {
  response.writeHead(200,{'Content-Type':'text/event-stream'});
  const delta={role:'assistant',content:'worker-private-draft'};
  response.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason:null}]})+'\n\n');
  const timer=setInterval(()=>response.write(': tick\n\n'),100);
  response.on('close',()=>{clearInterval(timer);onClose()});
}

for (const mode of ['review','work']) test('urgent correction stops '+mode+' children and reaches the parent once',async({page},info)=>{
  const calls=[];
  const choices=[];
  let closed=0;
  await withLocalModel(page,info,(messages,response,tools,choice)=>{
    choices.push(choice);
    calls.push(messages);
    if(!messages.some(m=>m.role==='user' && m.content.includes('new-scope'))){
      return holdChild(response,()=>closed++);
    }
    if(mode==='work' && calls.length===2)return {index:0,id:'revision',type:'function',function:{
      name:'plan_update',arguments:JSON.stringify({items:[{step:'Отозвать поручения',status:'completed'}]})}};
    response.writeHead(200,{'Content-Type':'text/event-stream'});
    const chunk=(delta,finish_reason=null)=>response.write('data: '+JSON.stringify({
      model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
    chunk({role:'assistant',content:'Учёл поправку'});
    chunk({},'stop');
    response.end('data: [DONE]\n\n');
  },async({cwd,home,ready})=>{
    for (const file of ['a.txt','b.txt']) writeFileSync(resolve(cwd,file),'unchanged');
    const field=page.getByLabel('Задача',{exact:true});
    const correction=page.getByRole('checkbox',{name:'Поправка к плану'});
    await field.fill(mode==='review'?'/review --pair Проверь оба файла':'/work a.txt | b.txt | Исправь текст');
    await page.getByLabel('Отправить',{exact:true}).click();
    await expect.poll(()=>calls.length).toBe(1);
    await field.fill('queued-detail');
    await page.getByRole('button',{name:'В очередь',exact:true}).click();
    await expect(page.locator('.accepted small')).toHaveText('В очереди');
    await page.reload();
    await expect(page.locator('.accepted small')).toHaveText('В очереди');
    expect(closed).toBe(0);
    await field.fill('new-scope');
    await correction.check();
    await page.getByRole('button',{name:'Поправить сейчас',exact:true}).click();
    await expect(page.locator('.feed')).toContainText('Учёл поправку');
    await ready();
    expect(closed).toBe(1);
    expect(calls).toHaveLength(mode==='work'?3:2);
    if(mode==='work'){
      expect(choices[1]?.function?.name).toBe('plan_update');
      const changed=page.locator('.plan-changes').last();
      await expect(changed).toContainText('поправок пользователя 1 · новых сообщений 1');
      await expect(changed).toContainText('Убран шаг 1 · ожидает · a.txt');
      await expect(changed).toContainText('Убран шаг 2 · ожидает · b.txt');
      await expect(changed).toContainText('Добавлен шаг 1 · выполнено · Отозвать поручения');
    }
    const request=calls[1].map(m=>m.content).join('\n');
    for(const note of ['queued-detail','new-scope']) expect(request.split(note)).toHaveLength(2);
    expect(request).not.toContain('worker-private-draft');
    await expect(page.locator('.accepted small')).toHaveText(['Добавлено в контекст','Поправка применена']);
    const folder=resolve(home,'projects');
    const db=new DatabaseSync(resolve(folder,readdirSync(folder)[0],'journal.db'),{readOnly:true});
    try {
      const children=db.prepare("SELECT status FROM runs WHERE parent_id IS NOT NULL").all();
      expect(children.map(r=>r.status)).toEqual(mode==='review'?['cancelled','cancelled']:['cancelled']);
      const revisions=db.prepare("SELECT payload FROM events WHERE kind='swarm.revised'").all();
      expect(revisions).toHaveLength(1);
      const rev=JSON.parse(revisions[0].payload);
      expect(rev.version).toBe(2);
      expect(rev.items.map(item=>item.change)).toEqual(['withdrawn','withdrawn']);
      expect(revisions[0].payload).not.toContain('new-scope');
      expect(revisions[0].payload).not.toContain('queued-detail');
      expect(db.prepare("SELECT COUNT(*) AS n FROM events WHERE kind='file.changed'").get().n).toBe(0);
      expect(db.prepare("SELECT COUNT(*) AS n FROM events WHERE kind='bus.accepted'").get().n).toBe(mode==='review'?0:1);
      expect(db.prepare("SELECT kind FROM bus_messages").all().map(row=>row.kind)).toEqual(mode==='review'?[]:['work_item.created']);
      expect(db.prepare("SELECT state,lease_owner,lease_expires FROM work_items").all()).toEqual(
        mode==='review'?[]:[{state:'draft',lease_owner:null,lease_expires:null}]);
      expect(db.prepare("SELECT json_extract(payload,'$.interrupted') AS value FROM events WHERE kind=?").get(mode+'.measured').value).toBe(1);
    } finally {db.close()}
    for (const file of ['a.txt','b.txt']) expect(readFileSync(resolve(cwd,file),'utf8')).toBe('unchanged');
  },{script:true});
});

for(const [mode,action] of [['second worker','cancel'],['audit','cancel'],['second worker','pause']])
test(action+' active '+mode+' preserves prior results',async({page},info)=>{
  test.setTimeout(60000);
  await page.setViewportSize({width:390,height:844});
  const audit=mode==='audit';
  const pause=action==='pause';
  let turn=0,held=0,closed=0;
  let resumed;
  const tool=(name,args)=>({index:0,id:'case'+turn,type:'function',function:{name,arguments:JSON.stringify(args)}});
  await withLocalModel(page,info,(messages,response,tools)=>{
    turn++;
    if(audit){
      if(turn===1)return tool('plan_update',{items:[{step:'Verify',status:'completed'}]});
      if(turn===2)return tool('bash',{cmd:'echo VERIFIED'});
      if(turn===3){
        response.writeHead(200,{'Content-Type':'text/event-stream'});
        for(const [delta,finish_reason] of [[{role:'assistant',content:'UNCONFIRMED FINAL'},null],[{},'stop']])
          response.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
        response.end('data: [DONE]\n\n');
        return;
      }
      expect(tools.map(t=>t.function.name)).toEqual(['finish']);
    }else{
      if(turn===1||turn===3)return tool('read',{path:'a.txt'});
      if(turn===2)return tool('edit',{path:'a.txt',old:'original',new:'replaced'});
      if(turn===4)return tool('finish',{status:'done',result:'replaced',evidence:['replaced'],open_issues:[]});
      if(pause&&turn===6){
        resumed=JSON.stringify(messages);
        response.writeHead(200,{'Content-Type':'text/event-stream'});
        for(const [delta,finish_reason] of [[{role:'assistant',content:'Первый файл сохранён.'},null],[{},'stop']])
          response.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
        response.end('data: [DONE]\n\n');
        return;
      }
    }
    held++;
    return holdChild(response,()=>closed++);
  },async({cwd,home,ready})=>{
    for (const file of ['a.txt','b.txt']) writeFileSync(resolve(cwd,file),'original');
    await page.getByLabel('Задача',{exact:true}).fill(audit?
      '/goal --audit ["a.txt"] --plan ["Verify"] echo VERIFIED :: Verify the greeting':
      '/work a.txt | b.txt | Replace original with replaced in each file');
    await page.getByLabel('Отправить',{exact:true}).click();
    // Includes starting two workers and persisting the first edit. The
    // separate pause clock starts once the next model stream is open.
    await expect.poll(()=>held,{timeout:20000}).toBe(1);
    await page.reload();
    const pending=page.waitForResponse(r=>r.url().endsWith('/api/tree'));
    await page.getByRole('button',{name:'Агенты',exact:true}).click();
    const response=await pending;
    expect(response.status()).toBe(200);
    const tree=await response.json();
    expect(tree.agents.map(a=>a.status)).toEqual(audit?['running','running']:['running','done','running']);
    expect(tree.agents.slice(1).every(a=>a.parent===tree.root)).toBe(true);
    for(const text of ['worker-private-draft','UNCONFIRMED FINAL','a.txt','replaced'])
      expect(JSON.stringify(tree)).not.toContain(text);
    const panel=page.getByRole('region',{name:'Дерево агентов'});
    await expect(panel.locator('details')).toHaveCount(tree.agents.length);
    await expect(panel.locator('summary').last()).toContainText('В работе');
    const worker=tree.agents.at(-1);
    expect(worker.model).toBe('Qwen3.8-27B-Q4_K_M.gguf');
    expect(worker.context.estimate).toBeGreaterThan(0);
    expect(worker.context.window).toBe(32768);
    expect(worker.quiet_ms).toBeGreaterThanOrEqual(0);
    if(!audit)expect(tree.agents[1].quiet_ms).toBeNull();
    await expect(panel.locator('summary').last()).toContainText(worker.model);
    await expect(panel.locator('summary').last()).toContainText('контекст ≈');
    await panel.locator('summary').last().click();
    await expect(panel).toContainText(worker.context.estimate+' из 32768 токенов');
    await expect(panel).toContainText('Без новых событий');
    await expect(panel).not.toContainText('Стоимость');
    await expect(panel).not.toContainText('Время GPU');
    await expect(panel).toContainText('Родитель '+tree.root);
    await expect(panel).toContainText('Расход токенов ещё не измерен');
    expect(tree.agents.every(a=>a.usage.metered===0)).toBe(true);
    expect(tree.agents.some(a=>a.usage.calls>0)).toBe(true);
    expect(await panel.evaluate(node=>node.scrollWidth<=node.clientWidth)).toBe(true);
    const requestId=response.request().postData();
    const fetchTree=([body,authorized])=>fetch('/api/tree',{method:'POST',body,
      headers:authorized?{'X-ZeroAgent':sessionStorage.getItem('zeroagent')}:{} }).then(r=>r.status);
    expect(await page.evaluate(fetchTree,[requestId,false])).toBe(401);
    expect(await page.evaluate(fetchTree,['0',true])).toBe(409);
    if(pause){
      await page.waitForResponse(r=>r.url().endsWith('/api/tree') && r.ok());
      await expect(panel.locator('details').last()).toHaveAttribute('open','');
    }
    await page.getByRole('button',{name:pause?'Пауза':'Отменить',exact:true}).click();
    await expect.poll(()=>closed).toBe(1);
    await ready();
    await expect(panel).toHaveCount(0);
    expect(await page.evaluate(fetchTree,[requestId,true])).toBe(409);
    expect(turn).toBe(audit?4:5);
    await expect(page.locator('.feed')).not.toContainText('UNCONFIRMED FINAL');
    expect(readFileSync(resolve(cwd,'a.txt'),'utf8')).toBe(audit?'original':'replaced');
    expect(readFileSync(resolve(cwd,'b.txt'),'utf8')).toBe('original');
    const folder=resolve(home,'projects');
    const db=new DatabaseSync(resolve(folder,readdirSync(folder)[0],'journal.db'),{readOnly:true});
    try {
      expect(db.prepare('SELECT status FROM runs WHERE parent_id IS NULL').get().status).toBe(pause?'paused':'cancelled');
      const events=db.prepare("SELECT e.seq,e.kind,e.payload FROM events e JOIN runs r ON r.id=e.run_id WHERE r.parent_id IS NULL AND e.kind IN ('control.requested','control.applied','control.ack') ORDER BY e.seq").all()
        .map(row=>({...row,body:JSON.parse(row.payload)}));
      expect(events.map(e=>e.body.action)).toEqual(Array(4).fill(action));
      expect(events.map(e=>e.body.status??e.kind)).toEqual(['control.requested','pending_safe_point','control.applied','applied']);
      expect(new Set(events.map(e=>e.body.command)).size).toBe(1);
      expect(db.prepare("SELECT max(e.seq) AS last FROM events e JOIN runs r ON r.id=e.run_id WHERE r.parent_id IS NOT NULL AND e.kind='run.status'").get().last).toBeLessThan(events.at(-1).seq);
      expect(db.prepare('SELECT status FROM runs WHERE parent_id IS NOT NULL ORDER BY status').all()
        .map(row=>row.status)).toEqual(audit?['cancelled']:['cancelled','done']);
      expect(db.prepare('SELECT state FROM work_items ORDER BY id').all().map(row=>row.state)).toEqual(audit?[]:['done',pause?'ready':'draft']);
      expect(db.prepare('SELECT count(*) AS n FROM work_items WHERE lease_expires IS NOT NULL').get().n).toBe(0);
      const report=JSON.parse(db.prepare('SELECT payload FROM events WHERE kind=?').get(audit?'review.measured':'work.measured').payload);
      expect(report.interrupted).toBe(true);
      expect(report.metered).toBe(0);
      if(audit)expect(report.passed).toBe(false);
      else expect(report.completed).toBe(1);
      if(pause){
        await page.reload();
        await page.getByLabel('Задача',{exact:true}).fill('/resume');
        await page.getByLabel('Отправить',{exact:true}).click();
        await page.getByLabel(/Номер задачи/).fill('1');
        await page.getByText('Ответить',{exact:true}).click();
        await expect(page.locator('.feed')).toContainText('Первый файл сохранён.');
        await ready();
        expect(turn).toBe(6);
        expect(resumed).toContain('out of two: interrupted');
        expect(resumed).not.toContain('worker-private-draft');
        await page.getByLabel('Задача',{exact:true}).fill('/progress');
        await page.getByLabel('Отправить',{exact:true}).click();
        await expect(page.locator('.feed')).toContainText('Файл №1 · изменён, итоговая версия прочитана · чтение #');
        await expect(page.locator('.feed')).toContainText('Файл №2 · работа прервана');
        expect(db.prepare("SELECT count(*) AS n FROM events WHERE kind='file.changed'").get().n).toBe(1);
        expect(readFileSync(resolve(cwd,'b.txt'),'utf8')).toBe('original');
      }
    }finally{db.close()}
  },{script:true});
});

// Populate the *active* run before its first pause. A million unrelated rows
// would not expose reverse scans of this run's event history.
function fillRunHistory(path){
  const db=new DatabaseSync(path);
  try{
    const run=db.prepare("SELECT id FROM runs WHERE parent_id IS NULL AND status='running'").get();
    const added=db.prepare(`WITH RECURSIVE numbers(n) AS (
      VALUES(1) UNION ALL SELECT n+1 FROM numbers WHERE n < 1000000
    ) INSERT INTO events(id,run_id,ts,actor,kind,schema_v,payload)
      SELECT cast(printf('%016x',n) AS BLOB),?,ts,'runtime','agent.heartbeat',schema_v,'{}'
      FROM numbers CROSS JOIN (SELECT ts,schema_v FROM events ORDER BY seq DESC LIMIT 1)`).run(run.id);
    expect(added.changes).toBe(1000000);
  }finally{db.close()}
}

for(const large of [false,true]) test('pause, reconnect to the task and cancel interrupt a pending model stream'+
  (large?' after one million events':''),async({page},info)=>{
  test.skip(large&&!process.env.BFG_TEST_NFR,'Large journal timing is opt-in');
  test.setTimeout(large?120000:50000);
  // Keep the workspace, browser and logs on the same volume while measuring
  // a separate ZA_HOME. Never run these tests against an existing profile.
  const root=process.env.BFG_TEST_NFR && process.env.BFG_TEST_NFR_PROFILE_ROOT;
  if(!root)return pendingStream(page,info,large);
  if(!isAbsolute(root))throw new Error('BFG_TEST_NFR_PROFILE_ROOT must be an absolute directory');
  const profile=mkdtempSync(resolve(root,'bfg-nfr-'));
  try{
    await pendingStream(page,info,large,profile);
  }finally{
    rmSync(profile,{recursive:true,maxRetries:5,retryDelay:200});
  }
});

async function pendingStream(page,info,large,profile){
  await page.setViewportSize({width:390,height:844});
  const receipts=[];
  const closed=[];
  const commits=process.env.BFG_TEST_NFR?[]:undefined;
  let requests=0,db;
  await withLocalModel(page,info,(_,response)=>{
    const call=++requests;
    response.on('close',()=>closed.push({call,at:performance.now()}));
    response.writeHead(200,{'Content-Type':'text/event-stream'});
    const delta={role:'assistant',content:'Фрагмент '+call};
    response.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason:null}]})+'\n\n');
    // Keep generating until the actual client abandons the HTTP response.
    const timer=setInterval(()=>response.write(': tick\n\n'),100);
    response.on('close',()=>clearInterval(timer));
  },async({home,ready})=>{
    const folder=resolve(home,'projects');
    db=resolve(folder,readdirSync(folder)[0],'journal.db');
    for(const [i,action] of ['Пауза','Отменить'].entries()){
      if(i===0){
        await page.getByLabel('Задача',{exact:true}).fill('Начни ответ');
        await page.getByLabel('Отправить',{exact:true}).click();
      }else{
        await page.getByRole('button',{name:'Меню',exact:true}).click();
        await page.getByRole('button',{name:'Продолжить',exact:true}).click();
        await page.getByLabel(/Номер задачи/).fill('1');
        await page.getByText('Ответить',{exact:true}).click();
      }
      const startWait=performance.now(),beforeModel=commits?.length;
      try{
        await expect.poll(()=>requests).toBe(i+1);
      }finally{
        if(commits)console.log('model timing',JSON.stringify({large,call:i+1,observed:requests===i+1,ms:performance.now()-startWait,transactions:commits.slice(beforeModel)}));
      }
      const button=page.getByRole('button',{name:action,exact:true});
      await expect(button).toBeEnabled();
      if(large&&i===0)fillRunHistory(db);
      const reader=new DatabaseSync(db,{readOnly:true});
      // The observer must not scan the run while looking for an absent command.
      const before=reader.prepare('SELECT max(seq) n FROM events').get().n;
      const settled=reader.prepare(`SELECT 1 FROM runs r JOIN events e ON r.id=e.run_id
        WHERE e.seq>? AND r.parent_id IS NULL AND r.status=? AND e.kind='control.ack' AND e.actor='runtime'
          AND json_extract(e.payload,'$.action')=? AND json_extract(e.payload,'$.status')='applied' LIMIT 1`);
      const requested=reader.prepare(`SELECT 1 FROM runs r JOIN events e ON r.id=e.run_id
        WHERE e.seq>? AND r.parent_id IS NULL AND e.kind='control.requested' AND e.actor='user'
          AND json_extract(e.payload,'$.action')=? LIMIT 1`);
      let start;
      try{
        if(i===1){
          const resume=reader.prepare("SELECT payload FROM events WHERE kind='control.ack' ORDER BY seq DESC LIMIT 1").get();
          const receipt=JSON.parse(resume.payload);
          expect(receipt).toMatchObject({action:'resume',status:'applied'});
          expect(receipt.generation).toBeGreaterThan(receipts[0].generation);
          receipts.push(receipt);
          const card=page.locator('article.stop').last();
          await expect(card.locator('summary')).toHaveText('Продолжение · Команда выполнена');
          await expect(page.getByRole('button',{name:'Пауза',exact:true})).toBeEnabled();
        }
        const from=commits?.length;
        let sent,responded;
        const act=req=>req.method()==='POST'&&req.url().endsWith('/api/act');
        const onRequest=req=>{if(act(req))sent??=performance.now()-start};
        const onResponse=res=>{if(act(res.request()))responded??=performance.now()-start};
        page.on('request',onRequest);
        page.on('response',onResponse);
        start=performance.now();
        await button.evaluate(node=>node.click());
        const dispatch=performance.now()-start;
        const command=i===0?'pause':'cancel';
        let visible,reads=0,slowestRead=0,slowestWait=0,previous=performance.now();
        // The socket may close before the stop and its receipt are durable.
        for(;;){
          const check=performance.now();
          slowestWait=Math.max(slowestWait,check-previous);
          const done=settled.get(before,i===0?'paused':'cancelled',command);
          if(!done && visible===undefined && requested.get(before,command))visible=performance.now()-start;
          previous=performance.now();
          slowestRead=Math.max(slowestRead,previous-check);
          reads++;
          if(done)break;
          if(performance.now()-start>2000) throw new Error('stop missing from journal');
          await new Promise(resolve=>setTimeout(resolve,5));
        }
        const applied=performance.now()-start;
        page.off('request',onRequest);
        page.off('response',onResponse);
        // Upper bounds from the same clock, including browser and poll delays.
        // Preserve the original end-to-end limit even for a slow first commit.
        // stderr is asynchronous. Include only samples already received by the observer.
        const transactions=commits?.slice(from);
        console.log('control timing',JSON.stringify({command,large,dispatch,sent,responded,requestVisible:visible??applied,applied,streamClosed:closed[i]?.at-start,reads,slowestRead,slowestWait,transactions}));
        console.log(action,'committed, ms',applied);
        // A latency miss fails the test, but still measure cancellation and
        // check every durable receipt in the same run.
        expect.soft(applied,action+' · статус и квитанция').toBeLessThanOrEqual(process.env.BFG_TEST_NFR && i===0 ? 200 : 2000);
        const row=reader.prepare("SELECT payload FROM events WHERE kind='control.ack' ORDER BY seq DESC LIMIT 1").get();
        receipts.push(JSON.parse(row.payload));
      }finally{reader.close()}
      await expect.poll(()=>closed.length).toBe(i+1);
      expect(closed[i].call).toBe(i+1);
      const ms=closed[i].at-start;
      console.log(action,'stream closed, ms',ms);
      expect(ms).toBeGreaterThanOrEqual(0);
      expect.soft(ms,action+' · остановка потока').toBeLessThanOrEqual(process.env.BFG_TEST_NFR && i===0 ? 200 : 2000);
      await ready();
      const notice=i===0?'Введите /resume для продолжения.':'Задача отменена.';
      await expect(page.locator('.note',{hasText:notice})).toHaveCount(1);
      await page.reload();
      await ready();
      const cards=page.locator('article.stop');
      await expect(cards).toHaveCount(receipts.length);
      for(const [index,receipt] of receipts.entries()){
        const card=cards.nth(index);
        await expect(card.locator('summary')).toHaveText(['Пауза','Продолжение','Отмена'][index]+' · Команда выполнена');
        await card.locator('summary').click();
        await expect(card.locator('small')).toHaveText('Команда '+receipt.command);
        expect(await card.evaluate(node=>node.scrollWidth<=node.clientWidth)).toBe(true);
      }
    }
    await page.getByLabel('Задача',{exact:true}).fill('/progress');
    await page.getByLabel('Отправить',{exact:true}).click();
    await ready();
    for(const receipt of receipts)
      await expect(page.locator('.note').last()).toContainText('Команда выполнена · '+receipt.command);
  },{commits,home:profile});
  const journal=new DatabaseSync(db,{readOnly:true});
  try {
    const rows=journal.prepare("SELECT hex(run_id) AS run,kind,payload FROM events WHERE kind IN ('run.status','control.requested','control.applied','control.ack') ORDER BY seq").all();
    expect(new Set(rows.map(r=>r.run)).size).toBe(1);
    const actions=rows.filter(r=>r.kind==='control.applied').map(r=>JSON.parse(r.payload).action);
    expect(actions).toEqual(['pause','resume','cancel']);
    const requests=rows.filter(r=>r.kind==='control.requested').map(r=>JSON.parse(r.payload));
    expect(requests.map(r=>r.action)).toEqual(actions);
    expect(requests[1].generation).toBeGreaterThan(requests[0].generation);
    expect(requests[2].generation).toBeGreaterThan(requests[1].generation);
    expect(new Set(requests.map(r=>r.command)).size).toBe(3);
    for(const request of requests){
      expect(request.command).toMatch(/^[a-f0-9]+$/);
      const timeline=rows.filter(row=>JSON.parse(row.payload).command===request.command)
        .map(row=>JSON.parse(row.payload).status??row.kind);
      expect(timeline).toEqual(['control.requested','pending_safe_point','control.applied','applied']);
    }
  } finally {journal.close();}
}

test('cancel from a phone stops the whole command tree and confirms the outcome',async({page},info)=>{
  test.setTimeout(30000);
  const tool={index:0,id:'tree',type:'function',function:{name:'bash',
    arguments:JSON.stringify({cmd:'node tree.cjs'})}};
  await withLocalModel(page,info,()=>tool,async({cwd,home,ready})=>{
    // Every process also exits on its own if the test or server is interrupted.
    writeFileSync(resolve(cwd,'tree.cjs'),`
const {spawn}=require('node:child_process');
const {writeFileSync}=require('node:fs');
const level=Number(process.argv[2]||0);
writeFileSync(level+'.pid',String(process.pid));
if(level<2)spawn(process.execPath,[__filename,String(level+1)],{stdio:'ignore',windowsHide:true});
setTimeout(()=>process.exit(0),15000);
`);
    await page.setViewportSize({width:390,height:844});
    await page.getByLabel('Задача',{exact:true}).fill('Запусти проверку дерева процессов');
    await page.getByLabel('Отправить',{exact:true}).click();
    const alive=pid=>{
      try{process.kill(pid,0);return true;}
      catch(e){if(e.code==='ESRCH')return false;throw e;}
    };
    const ids=[0,1,2].map(n=>resolve(cwd,n+'.pid'));
    await expect.poll(()=>ids.every(f=>existsSync(f)&&readFileSync(f,'utf8').length>0),
      {timeout:8000}).toBe(true);
    const pids=ids.map(f=>Number(readFileSync(f,'utf8')));
    expect(pids.every(n=>Number.isSafeInteger(n)&&n>1)).toBe(true);
    expect(new Set(pids).size).toBe(3);
    expect(pids.every(alive)).toBe(true);
    const pending=page.waitForResponse(r=>r.url().endsWith('/api/tree'));
    await page.getByRole('button',{name:'Агенты',exact:true}).click();
    const snapshot=await (await pending).json();
    expect(snapshot.agents[0].tool).toBe('bash');
    expect(JSON.stringify(snapshot)).not.toContain('tree.cjs');
    await expect(page.getByRole('region',{name:'Дерево агентов'})).toContainText('выполняется bash');
    const cancel=page.getByRole('button',{name:'Отменить',exact:true});
    await expect(cancel).toBeInViewport();
    await expect(page.locator('.feed')).not.toContainText('Задача отменена.');
    const start=performance.now();
    await cancel.click();
    await expect.poll(()=>pids.some(alive),{intervals:[10,20,25],timeout:2000}).toBe(false);
    const ms=performance.now()-start;
    console.log('command tree closed, ms',ms);
    expect(ms).toBeLessThanOrEqual(2000);
    await ready();
    await expect(page.locator('.note',{hasText:'Задача отменена.'})).toHaveCount(1);
    await expect(page.getByRole('button',{name:'Отменить',exact:true})).toHaveCount(0);
    expect(await page.evaluate(()=>document.documentElement.scrollWidth)).toBe(390);
    const folder=resolve(home,'projects');
    const db=new DatabaseSync(resolve(folder,readdirSync(folder)[0],'journal.db'),{readOnly:true});
    try{
      const events=db.prepare("SELECT kind,payload FROM events WHERE kind IN ('control.applied','run.status','tool.started') ORDER BY seq")
        .all().map(row=>[row.kind,JSON.parse(row.payload)]);
      expect(events.filter(([k])=>k==='tool.started').map(([,v])=>v.call_id)).toEqual(['tree']);
      expect(events.filter(([k])=>k==='control.applied').map(([,v])=>v.action)).toEqual(['cancel']);
      expect(events.at(-1)).toEqual(['run.status',expect.objectContaining({to:'cancelled'})]);
    }finally{db.close();}
    await page.reload();
    await ready();
    await expect(page.locator('.note',{hasText:'Задача отменена.'})).toHaveCount(1);
  });
});
