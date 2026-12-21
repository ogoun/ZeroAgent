import {test,expect} from '@playwright/test';
import {writeFileSync} from 'node:fs';
import {join} from 'node:path';
import {withLocalModel} from './test-model.js';

const click=(page,name)=>page.getByRole('button',{name,exact:true}).click();
const send=async(page,text)=>{
  await page.getByLabel('Задача',{exact:true}).fill(text);
  await page.getByLabel('Отправить',{exact:true}).click();
  await expect(page.locator('.accepted').last()).toHaveText(text);
};
const note=page=>page.locator('.note').last();
async function add(page,time,web=false,approve=true){
  await send(page,'/schedule monitor');
  for(const [label,text] of [['Тема','Изменения Cedar и Birch по notes.md сегодня'],['Время обзора',time],['Часовой пояс','UTC']]){
    await expect(page.locator('.answer')).toContainText(label);
    await page.locator('#answer').fill(text);
    await click(page,'Ответить');
  }
  await expect(page.locator('.answer')).toContainText('Разрешить поиск');
  await click(page,web?'Да (y)':'Нет (N)');
  await expect(page.locator('.answer')).toContainText('Разрешить запуски');
  await expect(page.locator('.feed')).toContainText(web?'веб разрешён':'веб выключен');
  await click(page,approve?'Да (y)':'Нет (N)');
}

test('daily monitor previews web permission and requires independent schedule approval',async({page},info)=>{
  let requests=0;
  await withLocalModel(page,info,()=>{requests++},async({ready})=>{
    await add(page,'09:00',true,false);
    await ready();
    await send(page,'/schedule');
    await expect(note(page)).toContainText('Нет заданий по расписанию');
    await add(page,'09:15');
    await expect(note(page)).toContainText('Задание 1 добавлено');
    await send(page,'/schedule');
    await expect(note(page)).toContainText('cron 15 9 * * *');
    await expect(note(page)).toContainText('Изучи только файлы проекта');
    await send(page,'/schedule report 1');
    await expect(note(page)).toContainText('пока нет завершённого отчёта');
    expect(requests).toBe(0);
  });
});

test('S5 changes keep only new rows over two real scheduler ticks',async({page},info)=>{
  test.skip(!process.env.BFG_TEST_NFR);
  test.setTimeout(175000);
  let requests=0;
  await withLocalModel(page,info,(messages,response)=>{
    requests++;
    expect(JSON.stringify(messages)).not.toContain('cedar-original');
    const content='shared-row\n'+(requests===1?'cedar-original':'cedar-revised');
    response.writeHead(200,{'Content-Type':'text/event-stream'});
    for(const [delta,finish_reason] of [[{role:'assistant',content},null],[{},'stop']])
      response.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
    response.end('data: [DONE]\n\n');
  },async({ready})=>{
    await send(page,'/schedule add');
    for(const text of ['every 60','UTC','Сравни решения в таблице']){
      await page.locator('#answer').fill(text);
      await click(page,'Ответить');
    }
    await click(page,'Нет (N)');
    await click(page,'Да (y)');
    await expect(note(page)).toContainText('Эту папку обслуживает bfg daemon');
    await ready();
    await expect.poll(()=>requests,{intervals:[3000,5000],timeout:150000}).toBe(2);
    await expect.poll(async()=>{
      await send(page,'/schedule changes 1');
      await ready();
      return note(page).innerText();
    },{timeout:10000}).toContain('cedar-revised');
    await expect(note(page)).not.toContainText('shared-row');
    await expect(note(page)).not.toContainText('cedar-original');
    await send(page,'/schedule report 1');
    await expect(note(page)).toContainText('shared-row');
    await expect(note(page)).toContainText('cedar-revised');
    expect(requests).toBe(2);
  },{script:true,daemon:true});
});

for(const live of [false,true])test('S5 daily review delivered through daemon and browser '+(live?'live':'fixture'),async({page},info)=>{
  test.skip(live?!process.env.BFG_TEST_LLAMA:!process.env.BFG_TEST_NFR);
  test.setTimeout(200000);
  let requests=0;
  await withLocalModel(page,info,(messages,response)=>{
    requests++;
    response.writeHead(200,{'Content-Type':'text/event-stream'});
    const content='| Решение | Изменение |\n| Cedar | Cache |\n| Birch | Retry |';
    for(const [delta,finish_reason] of [[{role:'assistant',content},null],[{},'stop']])
      response.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
    response.end('data: [DONE]\n\n');
  },async({cwd,ready})=>{
    const goal=new Date(Date.now()+70000);
    goal.setUTCSeconds(0,0);
    writeFileSync(join(cwd,'notes.md'),goal.toISOString().slice(0,10)+'\nCedar added caching to speed up lookups but needs more RAM.\nBirch added retries for failed requests but is slower.\n');
    await add(page,goal.toISOString().slice(11,16));
    await expect(note(page)).toContainText('Эту папку обслуживает bfg daemon');
    await ready();
    await send(page,'/schedule calendar');
    await expect(page.locator('.feed')).toContainText('Календарь активных заданий');
    await page.waitForTimeout(Math.max(0,+goal-Date.now()));
    await expect.poll(async()=>{
      await send(page,'/schedule history');
      await ready();
      return note(page).innerText();
    },{intervals:[1500,3000,5000],timeout:100000}).toContain('/schedule report 1');
    await page.reload();
    await ready();
    await send(page,'/schedule report 1');
    await expect(note(page)).toContainText('Отчёт задания 1');
    await expect(note(page)).toContainText('Cedar');
    await expect(note(page)).toContainText('Birch');
    await send(page,'/schedule changes 1');
    await expect(note(page)).toContainText('Первый отчёт');
    await send(page,'/schedule pause 1');
    await ready();
    if(!live)expect(requests).toBe(1);
  },{script:true,daemon:true,live});
});
