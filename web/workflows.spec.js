import {test,expect} from '@playwright/test';
import {DatabaseSync} from 'node:sqlite';
import {existsSync,readFileSync,readdirSync} from 'node:fs';
import {join} from 'node:path';
import {withLocalModel} from './test-model.js';

const action=(turn,name,args)=>({index:0,id:'step'+turn,type:'function',
  function:{name,arguments:JSON.stringify(args)}});
function finish(response,content){
  response.writeHead(200,{'Content-Type':'text/event-stream'});
  for(const [delta,finish_reason] of [[{role:'assistant',content},null],[{},'stop']])
    response.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
  response.end('data: [DONE]\n\n');
}
function hold(response){
  response.writeHead(200,{'Content-Type':'text/event-stream'});
  response.write(': waiting for control\n\n');
  const timer=setInterval(()=>response.write(': tick\n\n'),100);
  response.on('close',()=>clearInterval(timer));
}
const button=(page,name)=>page.getByRole('button',{name,exact:true});
async function send(page,text){
  await page.getByLabel('Задача',{exact:true}).fill(text);
  await page.getByLabel('Отправить',{exact:true}).click();
}
const view=(dir,path)=>readFileSync(join(dir,path),'utf8').replaceAll('\r\n','\n');

test('S3 approve a new project, test it and publish into an isolated local directory',async({page},info)=>{
  test.setTimeout(60000);
  const goal='Создай модуль сложения двух чисел. Проверь его и выложи внутри проекта в dist.';
  const steps=['Проект › Написать спецификацию','Проект › Реализовать сложение',
    'Выпуск › Проверить три примера','Выпуск › Выложить в dist'];
  const files=[
    ['SPEC.md','# Сложение\n\nМодуль sum.cjs экспортирует сумму двух чисел, в том числе отрицательных.\n'],
    ['sum.cjs','module.exports = (a,b) => a+b;\n'],
    ['release.cjs',[
      "const fs=require('node:fs'), assert=require('node:assert/strict'), add=require('./sum.cjs');",
      "assert.equal(add(3,5),8); assert.equal(add(-7,1),-6); assert.equal(add(0,0),0);",
      "fs.mkdirSync('dist');",
      "fs.copyFileSync('sum.cjs','dist/sum.cjs',fs.constants.COPYFILE_EXCL);",
      "assert.equal(require('./dist/sum.cjs')(8,-1),7);",
      "console.log('PUBLISHED_3_TESTS');\n"].join('\n')]
  ];
  const cmd='node release.cjs';
  const calls=[];
  await withLocalModel(page,info,(messages,response)=>{
    calls.push(messages);
    const n=calls.length;
    const plan=active=>action(n,'plan_update',{items:steps.map((step,i)=>({
      step,status:i<active?'completed':i===active?'in_progress':'pending'
    }))});
    if(n===1)return plan(0);
    if(n>=2 && n<=4){
      const [path,content]=files[n-2];
      return action(n,'edit',{path,old:'',new:content});
    }
    if(n===5)return plan(2);
    if(n===6)return action(n,'bash',{cmd});
    if(n===7)return plan(4);
    finish(response,'Модуль опубликован в dist/sum.cjs.');
  },async({cwd,ready})=>{
    await page.setViewportSize({width:390,height:844});
    const answer=async(prompt,text)=>{
      await expect(page.locator('.answer label')).toContainText(prompt);
      await page.locator('#answer').fill(text);
      await button(page,'Ответить').click();
    };
    await button(page,'Меню').click();
    await button(page,'Составить план').click();
    await answer('Цель задачи',goal);
    await answer('Команда проверки',cmd);
    await answer('Название фазы 1','Проект');
    await answer('Шаги фазы','Написать спецификацию | Реализовать сложение');
    await answer('Название фазы 2','Выпуск');
    await answer('Шаги фазы','Проверить три примера | Выложить в dist');
    await answer('Название фазы 3','');
    await expect(page.locator('.answer')).toContainText('Утвердить план');
    expect(calls).toHaveLength(0);
    expect(existsSync(join(cwd,'dist'))).toBe(false);
    await button(page,'Да (y)').click();
    await expect.poll(()=>calls.length,{timeout:25000}).toBeGreaterThanOrEqual(8);
    await ready();
    expect(calls).toHaveLength(8);
    expect(JSON.stringify(calls[0])).toContain(goal);
    expect(JSON.stringify(calls[6])).toContain('PUBLISHED_3_TESTS');
    for(const [path,content] of files)expect(view(cwd,path)).toBe(content);
    expect(view(cwd,'dist/sum.cjs')).toBe(files[1][1]);
    await page.reload();
    const card=page.locator('article.plan').last();
    await expect(card).toContainText('Утверждённый план совпадает');
    await card.getByText('Проверки запуска').click();
    await ready();
    const report=page.getByRole('dialog',{name:'План и проверки'});
    await expect(report).toContainText('код 0 · '+cmd);
    await expect(report).toContainText('Выпуск · Выполнено · 2/2');
    await page.keyboard.press('Escape');
    await expect(report).toHaveCount(0);
  },{script:true});
});

test('an old pending question does not mark the latest finished conversation after restart',async({page},info)=>{
  test.setTimeout(60000);
  await page.setViewportSize({width:1400,height:950});
  const tree=page.locator('.catalog>button');
  const item=page.locator('.catalog [aria-current]');
  const rows=page.locator('.choices details');
  const old='Спроси меня о проекте ALPHA';
  const latest='Объясни что такое HTTP для BRAVO';
  const done='BRAVO ответ готов.';
  let modelPort,calls=0;
  const model=(_,res)=>{
    if(++calls===1)return action(1,'ask_user',{question:'Куда сохранить отчёт ALPHA?'});
    finish(res,done);
  };
  await withLocalModel(page,info,model,async({ready,endpointUrl})=>{
    modelPort=Number(new URL(endpointUrl).port);
    await send(page,old);
    await page.locator('#answer').press('Escape');
    await ready();
    await tree.click();
    await expect(item).toContainText('Нужен ответ');
    await send(page,'/new');
    await ready();
    await expect(item).not.toContainText('Нужен ответ');
    await send(page,latest);
    await expect(page.locator('.feed')).toContainText(done);
    await ready();
    await expect(item).toContainText('Готов к работе');
  },{script:true});
  await withLocalModel(page,info,model,async({ready})=>{
    await expect(page.locator('.feed')).toContainText(done);
    await tree.click();
    await expect(item).toContainText('Готов к работе');
    await expect(item).not.toHaveClass(/attention/);
    await send(page,'/resume');
    await expect(rows).toHaveCount(1);
    await expect(rows).toContainText('ALPHA');
    await expect(page.locator('.feed')).toContainText('Последний запуск завершён.');
    await page.keyboard.press('Escape');
    await ready();
    await send(page,'/history');
    await expect(rows).toHaveCount(1);
    await expect(rows).toContainText('BRAVO');
    expect(calls).toBe(2);
    await page.keyboard.press('Escape');
    await ready();
  },{script:true,modelPort,trusted:null});
});

test('compare similar paused tasks on a phone and resume only the selected run',async({page},info)=>{
  test.setTimeout(60000);
  const calls=[];
  const prefix='Проверь отчёт за декабрь и подготовь список уточнений. '.repeat(3);
  const markers=['ARCHIVE-ONE','ARCHIVE-TWO'];
  await withLocalModel(page,info,(messages,response)=>{
    calls.push(messages);
    if(calls.length<=2)return hold(response);
    finish(response,'Выбран нужный отчёт.');
  },async({ready})=>{
    await page.setViewportSize({width:360,height:780});
    for(const [i,marker] of markers.entries()){
      await send(page,prefix+'\n'+marker+' <img src=x>');
      await expect.poll(()=>calls.length).toBe(i+1);
      await button(page,'Пауза').click();
      await ready();
    }
    await send(page,'/resume');
    const list=page.locator('.choices details');
    await expect(list).toHaveCount(2);
    await expect(list.locator('summary').first()).not.toContainText('ARCHIVE-');
    await expect(page.locator('#prompt')).toBeFocused();
    for(const [i,marker] of markers.entries()){
      const row=list.filter({hasText:marker});
      const run=await row.locator('code').textContent();
      await expect(row.locator('summary')).toContainText('ID …'+run.slice(-8));
      await row.locator('summary').click();
      await expect(row.locator('p')).toBeVisible();
      await expect(row.locator('p')).toContainText(marker+' <img src=x>');
      await expect(row.locator('img')).toHaveCount(0);
      await expect(row.locator('code')).toHaveText(/^[0-9a-f-]{36}$/);
      await expect(row).toContainText(/Шаг \d+/);
      await expect(row.locator('time')).toHaveAttribute('datetime',/^\d{4}-\d\d-\d\dT/);
      await expect(row.locator('p')).toBeInViewport();
      expect(await page.locator('.request').evaluate(el=>el.scrollWidth<=el.clientWidth)).toBe(true);
      if(i===0)await page.screenshot({path:info.outputPath('preview360.png')});
    }
    await page.keyboard.press('Escape');
    await ready();
    await expect(list).toHaveCount(0);
    await send(page,'/resume');
    await expect(list).toHaveCount(2);
    await page.reload();
    await expect(list).toHaveCount(2);
    const older=list.filter({hasText:markers[0]});
    await older.locator('summary').click();
    expect(calls).toHaveLength(2);
    await older.getByRole('button',{name:/Продолжить/}).click();
    await expect(page.locator('.feed')).toContainText('Выбран нужный отчёт.');
    await ready();
    expect(calls).toHaveLength(3);
    expect(JSON.stringify(calls[2])).toContain(markers[0]);
    expect(JSON.stringify(calls[2])).not.toContain(markers[1]);
  },{script:true});
});

test('resume a cancelled model stream in a copy on a different endpoint after one edit',async({page},info)=>{
  test.setTimeout(50000);
  const calls=[];
  await withLocalModel(page,info,(messages,response)=>{
    const n=calls.push(messages);
    if(n===1)return action(n,'edit',{path:'once.txt',old:'',new:'ONLY-ONCE'});
    if(n===2 || n===3)return hold(response);
    finish(response,'Готово после восстановления.');
  },async({cwd,home,ready})=>{
    await page.setViewportSize({width:390,height:844});
    await send(page,'Сохрани ONLY-ONCE в once.txt и проверь результат.');
    await expect.poll(()=>calls.length).toBe(2);
    await button(page,'Пауза').click();
    await ready();
    await send(page,'/resume');
    const row=page.locator('.choices details');
    await row.locator('summary').click();
    await row.getByRole('button',{name:/Продолжить · first/}).click();
    await expect.poll(()=>calls.length).toBe(3);
    await button(page,'Отменить').click();
    await ready();
    await expect(page.locator('.feed')).toContainText('Через /resume можно продолжить в копии');
    await send(page,'/model second');
    await expect(page.locator('.feed')).toContainText('second');
    await ready();
    await send(page,'/resume');
    await expect(row).toHaveCount(1);
    await expect(row.locator('summary')).toContainText('Отменено');
    await row.locator('summary').click();
    await expect(row).toContainText('ONLY-ONCE');
    await page.keyboard.press('Escape');
    await ready();
    await send(page,'/resume');
    await row.locator('summary').click();
    expect(calls).toHaveLength(3);
    await expect(row.getByRole('button',{name:/в копии · first/})).toBeVisible();
    await row.getByRole('button',{name:/в копии · second/}).click();
    await expect(page.locator('.feed')).toContainText('Готово после восстановления.');
    await ready();
    expect(calls).toHaveLength(4);
    expect(JSON.stringify(calls[3])).toContain('Continued from a cancelled task');
    expect(calls[3].some(m=>m.role==='tool')).toBe(true);
    expect(view(cwd,'once.txt')).toBe('ONLY-ONCE');
    await send(page,'/resume');
    await expect(page.locator('.feed')).toContainText('нет задач на паузе или доступных для восстановления');
    await ready();
    const projects=join(home,'projects');
    const db=new DatabaseSync(join(projects,readdirSync(projects)[0],'journal.db'),{readOnly:true});
    try {
      const runs=db.prepare('SELECT hex(id) id,hex(fork_of) src,status FROM runs ORDER BY created_at').all();
      expect(runs.map(r=>r.status)).toEqual(['cancelled','done']);
      expect(runs[1].src).toBe(runs[0].id);
      expect(db.prepare("SELECT count(*) n FROM events WHERE kind='file.changed'").get().n).toBe(1);
      expect(db.prepare("SELECT json_extract(payload,'$.endpoint') ep FROM events WHERE kind='model.request' ORDER BY seq DESC LIMIT 1").get().ep).toBe('second');
    } finally {db.close();}
  },{script:true,twoModels:true});
});

test('switching models shares eligible messages only after consent and the next send',async({page},info)=>{
  const calls=[];
  await withLocalModel(page,info,(messages,response)=>{
    calls.push(messages);
    finish(response,'TURN-FIXTURE-'+calls.length);
  },async({ready})=>{
    await send(page,'Сохрани в диалоге цель PROJECT-FLAG без правок.');
    await expect(page.locator('.feed')).toContainText('TURN-FIXTURE-1');
    await ready();
    for(const [model,answer,turn] of [['second','Да (y)',2],['first','Нет (N)',3]]){
      await page.getByTitle('Выбрать модель',{exact:true}).click();
      await button(page,'Выбрать '+model).click();
      const card=page.locator('.answer');
      await expect(card).toContainText('Разрешения не переносятся');
      await button(card,answer).click();
      await ready();
      expect(calls).toHaveLength(turn-1);
      await send(page,'Уточни цель.');
      await expect(page.locator('.feed')).toContainText('TURN-FIXTURE-'+turn);
      await ready();
      expect(JSON.stringify(calls.at(-1)).includes('PROJECT-FLAG')).toBe(turn===2);
    }
  },{script:true,twoModels:true});
});

test('switching models keeps general chat visible, transfers only with consent and leaves project selection alone',async({page},info)=>{
  const calls=[];
  await withLocalModel(page,info,(messages,response)=>{
    calls.push(messages.slice(1).map(m=>m.content));
    finish(response,'CHAT-TURN-'+calls.length);
  },async({ready})=>{
    const feed=page.locator('.feed');
    const picker=page.getByTitle('Выбрать модель',{exact:true});
    const ask=async text=>{
      const turn=calls.length+1;
      await send(page,text);
      await expect(feed).toContainText('CHAT-TURN-'+turn);
      await ready();
    };
    const select=async(id,answer)=>{
      await picker.click();
      await button(page,'Выбрать '+id).click();
      const card=page.locator('.answer');
      await expect(card).toContainText('реплики общего разговора');
      await button(card,answer).click();
      await ready();
      await expect(feed).toContainText('CHAT-TURN-1');
    };
    await send(page,'/chat');
    await expect(page.locator('.path strong')).toHaveText('Общий разговор');
    await ready();
    await ask('Первый вопрос');
    await select('second','Да (y)');
    await ask('Второй вопрос');
    expect(calls[1]).toEqual(['Первый вопрос','CHAT-TURN-1','Второй вопрос']);
    await send(page,'/back');
    await expect(page.locator('.path strong')).not.toHaveText('Общий разговор');
    await ready();
    await expect(page.getByText('CHAT-TURN-1')).toBeHidden();
    await expect(picker).toHaveText('first');
    await picker.click();
    await expect(button(page,'Выбрать second')).toBeVisible();
    await page.keyboard.press('Escape');
    await send(page,'/chat');
    await expect(page.locator('.path strong')).toHaveText('Общий разговор');
    await ready();
    await select('first','Нет (N)');
    await ask('Третий вопрос');
    expect(calls[2]).toEqual(['Третий вопрос']);
    await expect(feed).toContainText('CHAT-TURN-2');
    await send(page,'/new');
    await expect(feed).toContainText('Общий разговор очищен');
    await expect(feed).not.toContainText('CHAT-TURN-1');
  },{trusted:null,twoModels:true});
});

test('completed conversation preview keeps the previous compatible user request private to the picker',async({page},info)=>{
  const calls=[];
  await withLocalModel(page,info,(messages,response)=>{
    calls.push(messages);
    finish(response,'RESULT-FIXTURE-'+calls.length);
  },async({ready})=>{
    for(const text of ['Опиши список работ для HISTORY-123','А потом?']){
      await send(page,text);
      await expect(page.locator('.feed')).toContainText('RESULT-FIXTURE-'+(text.startsWith('А')?2:1));
      await ready();
    }
    await send(page,'/history');
    const row=page.locator('.choices details').filter({hasText:'А потом?'});
    await row.locator('summary').click();
    await expect(row).toContainText('Предыдущий запрос');
    await expect(row).toContainText('HISTORY-123');
    await expect(row).not.toContainText('RESULT-FIXTURE');
    await row.getByRole('button',{name:/Открыть разговор/}).click();
    await ready();
    expect(calls).toHaveLength(2);
  },{script:true});
});

test('S9 pause, reconnect and redirect a resumed run without repeating completed edits',async({page},info)=>{
  test.setTimeout(45000);
  const calls=[];
  const correction='Не создавай old.txt. Вместо него запиши NEW в new.txt.';
  await withLocalModel(page,info,(messages,response,tools,choice)=>{
    calls.push({messages,choice});
    const n=calls.length;
    if(n===1)return action(n,'plan_update',{items:[
      {step:'Сохранить первую часть',status:'in_progress'},
      {step:'Записать old.txt',status:'pending'}]});
    if(n===2)return action(n,'edit',{path:'kept.txt',old:'',new:'KEEP'});
    if(n===3 || n===4)return hold(response);
    if(n===5)return action(n,'plan_update',{items:[
      {step:'Сохранить первую часть',status:'completed'},
      {step:'Записать new.txt',status:'in_progress'}]});
    if(n===6)return action(n,'edit',{path:'new.txt',old:'',new:'NEW'});
    if(n===7)return action(n,'plan_update',{items:[
      {step:'Сохранить первую часть',status:'completed'},
      {step:'Записать new.txt',status:'completed'}]});
    finish(response,'Сохранены kept.txt и new.txt.');
  },async({cwd,home,ready})=>{
    await page.setViewportSize({width:390,height:844});
    await send(page,'Запиши KEEP в kept.txt, затем создай old.txt.');
    await expect.poll(()=>calls.length).toBe(3);
    await button(page,'Пауза').click();
    await ready();
    expect(view(cwd,'kept.txt')).toBe('KEEP');
    await page.reload();
    await ready();
    await send(page,'/resume');
    const item=page.locator('.choices details');
    await item.locator('summary').click();
    await expect(item).toContainText('Открытые пункты плана');
    await expect(item).toContainText('Записать old.txt');
    expect(calls).toHaveLength(3);
    await page.getByLabel(/Номер задачи/).fill('1');
    await button(page,'Ответить').click();
    await expect.poll(()=>calls.length).toBe(4);
    const field=page.getByLabel('Задача',{exact:true});
    await field.fill(correction);
    await button(page,'В очередь').click();
    await button(page,'Подготовить отмену шага').last().click();
    await expect(field).toHaveValue('Отмени шаг «Записать old.txt»');
    await expect(page.getByRole('checkbox',{name:'Поправка к плану'})).toBeChecked();
    await button(page,'Поправить сейчас').click();
    await expect(page.locator('.feed')).toContainText('Сохранены kept.txt и new.txt.',{timeout:12000});
    await ready();
    expect(calls).toHaveLength(8);
    expect(JSON.stringify(calls[4].messages)).toContain(correction);
    expect(JSON.stringify(calls[4].messages)).toContain('Отмени шаг «Записать old.txt»');
    expect(calls[4].choice?.function?.name).toBe('plan_update');
    expect(view(cwd,'kept.txt')).toBe('KEEP');
    expect(view(cwd,'new.txt')).toBe('NEW');
    expect(existsSync(join(cwd,'old.txt'))).toBe(false);
    const projects=join(home,'projects');
    const db=new DatabaseSync(join(projects,readdirSync(projects)[0],'journal.db'),{readOnly:true});
    try{
      const events=db.prepare("SELECT kind,hex(run_id) AS run,payload FROM events WHERE kind IN ('file.changed','control.ack') ORDER BY seq").all();
      expect(new Set(events.map(e=>e.run)).size).toBe(1);
      expect(events.filter(e=>e.kind==='file.changed')).toHaveLength(2);
      const ack=events.filter(e=>e.kind==='control.ack').map(e=>JSON.parse(e.payload));
      expect(ack.filter(e=>e.status==='applied').map(e=>e.action)).toEqual(expect.arrayContaining(['pause','resume']));
      expect(events.at(0).kind).toBe('file.changed');
      expect(events.at(-1).kind).toBe('file.changed');
    }finally{db.close();}
  },{script:true});
});
