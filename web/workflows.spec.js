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
