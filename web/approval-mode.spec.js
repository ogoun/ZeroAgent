import {test,expect} from '@playwright/test';
import {DatabaseSync} from 'node:sqlite';
import {readdirSync,writeFileSync} from 'node:fs';
import {resolve} from 'node:path';
import {withLocalModel} from './test-model.js';

function batch(res,names) {
  const calls=names.map((name,index)=>typeof name==='object'?{...name,index}:{index,id:name,type:'function',
    function:{name:'bash',arguments:JSON.stringify({cmd:'echo '+name})}});
  res.writeHead(200,{'Content-Type':'text/event-stream'});
  const data=calls.length ? [[{role:'assistant',content:null},null],[{tool_calls:calls},null],[{},'tool_calls']]
    : [[{role:'assistant',content:'Проверка завершена'},null],[{},'stop']];
  for(const [delta,finish_reason] of data)
    res.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
  res.end('data: [DONE]\n\n');
}
function inspect(home) {
  const base=resolve(home,'projects');
  const db=new DatabaseSync(resolve(base,readdirSync(base)[0],'journal.db'),{readOnly:true});
  try {
    const rows=db.prepare("select kind,payload from events where kind in ('tool.started','interrupt.opened') order by seq").all();
    const log=db.prepare("select action,payload from audit where action in ('approval.resolved','terminal.mode') order by seq").all();
    return {prompts:rows.filter(r=>r.kind==='interrupt.opened').length,
      actions:rows.filter(r=>r.kind==='tool.started').map(r=>JSON.parse(r.payload).decision.action),
      log:log.map(r=>JSON.parse(r.payload))};
  }finally{db.close()}
}
async function start(page,text){
  await page.getByLabel('Задача',{exact:true}).fill(text);
  await page.getByLabel('Отправить',{exact:true}).click();
}
for(const remember of [false,true])test('Auto from a pending local approval covers the batch, then '+(remember?'survives a restart until trust changes':'expires with the task'),async({page},info)=>{
  test.setTimeout(60000);
  const mode=page.getByLabel('Режим работы');
  const card=page.locator('.answer');
  const calls=[['first','second'],['third'],[]];
  let workspace;
  await withLocalModel(page,info,(_,res)=>batch(res,calls.shift()),async({ready,home,cwd})=>{
    workspace=cwd;
    await mode.selectOption('ask');
    await expect(mode).toHaveValue('ask');
    await page.setViewportSize({width:remember?390:980,height:740});
    await start(page,'Проверь три обычные команды.');
    await expect(card).toContainText('из-за режима задачи');
    await page.reload();
    await expect(card).toContainText('из-за режима задачи');
    const menu=page.getByLabel('Меню',{exact:true});
    if(await menu.isVisible())await menu.click();
    await page.locator('aside').getByRole('button',{name:'Настройки',exact:true}).click();
    await expect(page.locator('dialog[open]')).toContainText('доступны для просмотра');
    await page.keyboard.press('Escape');
    await expect(page.locator('dialog[open]')).toHaveCount(0);
    await expect(card).toContainText('из-за режима задачи');
    await card.getByText('Без подтверждений…').click();
    const action=card.getByRole('button',{name:remember?'Авто для этой папки':'Авто до конца задачи'});
    const note=card.getByLabel('Причина отказа');
    await note.fill('стоп');
    await expect(action).toBeDisabled();
    await note.fill('');
    await expect(action).toBeEnabled();
    await action.scrollIntoViewIfNeeded();
    expect(await card.evaluate(node=>node.scrollWidth===node.clientWidth)).toBe(true);
    await card.screenshot({path:info.outputPath('approval.png')});
    await action.click();
    await expect(page.locator('.feed')).toContainText('Проверка завершена',{timeout:15000});
    await ready();
    expect(calls).toHaveLength(0);
    await expect(mode).toHaveValue(remember?'auto':'ask');
    const data=inspect(home);
    expect(data.prompts).toBe(1);
    expect(data.actions).toEqual(['approved','allow','allow']);
    expect(data.log[0]).toMatchObject({approved:true,mode:'auto',remember});
    expect(data.log).toHaveLength(remember?2:1);
  },{script:true});
  const once=()=>({index:0,id:'more',type:'function',function:{name:'bash',arguments:'{"cmd":"echo more"}'}});
  await withLocalModel(page,info,once,async({ready})=>{
    await expect(mode).toHaveValue(remember?'auto':'ask');
    await start(page,'Следующая задача');
    if(!remember)await card.getByText('Нет (N)').click();
    await expect(page.locator('.feed')).toContainText('Ответ принят');
    await ready();
  },{trusted:null});
  if(remember){
    writeFileSync(resolve(workspace,'AGENTS.md'),'Updated instructions');
    await withLocalModel(page,info,once,async()=>{
      await expect(mode).toHaveValue('ask');
    },{trusted:null});
  }
});

test('idle Auto for this folder requires confirmation and survives a restart',async({page},info)=>{
  const mode=page.getByLabel('Режим работы');
  await withLocalModel(page,info,()=>{},async({ready})=>{
    await mode.selectOption('ask');
    await expect(mode).toHaveValue('ask');
    for(const allow of [false,true]){
      await mode.selectOption('auto save');
      await expect(page.locator('.answer')).toContainText('Запомнить');
      await page.getByText(allow?'Да (y)':'Нет (N)').click();
      await ready();
      await expect(mode).toHaveValue(allow?'auto':'ask');
    }
  });
  await withLocalModel(page,info,()=>{},async()=>{
    await expect(mode).toHaveValue('auto');
  },{trusted:null});
});

test('a separate access decision inside the same batch keeps the task in Auto',async({page},info)=>{
  test.setTimeout(45000);
  const file=info.outputPath('outside.txt');
  writeFileSync(file,'fixture only');
  const outside={id:'outside',type:'function',function:{name:'read',arguments:JSON.stringify({path:file})}};
  const calls=[['first',outside,'second'],['third'],[]];
  await withLocalModel(page,info,(_,res)=>batch(res,calls.shift()),async({ready,home})=>{
    const mode=page.getByLabel('Режим работы');
    await mode.selectOption('ask');
    await expect(mode).toHaveValue('ask');
    await start(page,'Проверь команды и запрос на чтение.');
    const card=page.locator('.answer');
    await card.getByText('Без подтверждений…').click();
    await card.getByText('Авто до конца задачи').click();
    await expect(card).toContainText('за пределами проекта',{timeout:15000});
    await expect(card.getByText('Без подтверждений…')).toHaveCount(0);
    await card.getByText('Нет (N)').click();
    await expect(page.locator('.feed')).toContainText('Проверка завершена',{timeout:15000});
    await ready();
    expect(inspect(home).prompts).toBe(2);
    await expect(mode).toHaveValue('ask');
  },{script:true});
});
