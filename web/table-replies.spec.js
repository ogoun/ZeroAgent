import {test,expect} from '@playwright/test';
import {DatabaseSync} from 'node:sqlite';
import {readdirSync,writeFileSync} from 'node:fs';
import {join} from 'node:path';
import {withLocalModel} from './test-model.js';

test('older native reads remain recoverable after the file changes on disk',async({page},info)=>{
  const calls=[],cwd=info.outputPath('workspace');
  const data=Array.from({length:650},(_,i)=>'product-'+i+' at shelf '+(i+5)).join('\n');
  const needle='product-312 at shelf 317';
  await withLocalModel(page,info,(messages,response)=>{
    const text=messages.map(m=>m.content||'').join('\n');
    calls.push(text);
    const tool=(name,args)=>({index:0,id:'call_'+calls.length,type:'function',function:{name,arguments:JSON.stringify(args)}});
    if(calls.length===1)return tool('read',{path:'shelves.txt'});
    if(calls.length===2){
      writeFileSync(join(cwd,'shelves.txt'),'updated after original read');
      return tool('read',{path:'other.txt'});
    }
    if(calls.length===3){
      const table=/table="(read-[0-9a-f]{24})"/.exec(text)?.[1];
      if(table)return tool('read_table',{table,contains:'product-312 '});
    }
    response.writeHead(200,{'Content-Type':'text/event-stream'});
    for(const [delta,finish_reason] of [[{role:'assistant',content:'Снимок проверен'},null],[{},'stop']])
      response.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
    response.end('data: [DONE]\n\n');
  },async({ready})=>{
    writeFileSync(join(cwd,'shelves.txt'),data);
    writeFileSync(join(cwd,'other.txt'),'newest data');
    await page.getByRole('button',{name:'Настройки',exact:true}).click();
    const settings=page.getByRole('dialog',{name:'Настройки',exact:true});
    await settings.getByText('Изменить',{exact:true}).click();
    await settings.getByLabel('Хранить старые результаты чтения файлов по строкам').selectOption('true');
    const history=settings.getByLabel('Читать давние длинные ответы агента по строкам');
    await expect(history).toHaveValue('');
    await history.selectOption('true');
    const help=settings.getByLabel('Загружать подробную справку инструментов по запросу (от 32К)');
    await help.selectOption('true');
    await settings.getByText('Применить',{exact:true}).click();
    await expect(page.locator('.feed')).toContainText('Настройки применены');
    await ready();
    await page.reload();
    await ready();
    await page.getByRole('button',{name:'Настройки',exact:true}).click();
    await settings.getByText('Изменить',{exact:true}).click();
    await expect(help).toHaveValue('true');
    await expect(history).toHaveValue('true');
    await page.keyboard.press('Escape');
    await expect(settings).toBeHidden();
    await page.getByLabel('Задача',{exact:true}).fill('Проверь полку по исходному снимку и второй файл');
    await page.getByLabel('Отправить',{exact:true}).click();
    await expect(page.locator('.feed')).toContainText('Снимок проверен',{timeout:15000});
    expect(calls).toHaveLength(4);
    expect(calls[1]).toContain(needle);
    expect(calls[2]).not.toContain(needle);
    expect(calls[2]).toContain('newest data');
    expect(calls[3]).toContain(needle);
    expect(calls[3]).not.toContain('updated after original read');
    expect(calls[3]).not.toContain('product-313');
  },{script:true,cwd});
});

for(const kind of ['CSV','log','UTC log'])test('a pasted '+kind+' reply survives reconnect and read_table retrieves an interior record',async({page},info)=>{
  const raw=kind==='UTC log',log=kind!=='CSV';
  const calls=[];
  const data=Array.from({length:raw?864:1350},(_,i)=>raw?'2026-01-01T10:00:00Z INFO unit '+(i+1)+' !':
    log?'unit '+(i+1)+' value '+(5000-i):[i+1,19*i+7,5000-i].join(','));
  const original=['Observations',raw?'':log?'```log':'number,value,sample',...data,log&&!raw?'```':'','End of observations.'].filter(Boolean).join('\n');
  expect(Buffer.byteLength(original)).toBeLessThanOrEqual(32768);
  const target=842,needle=data[target-1];
  await withLocalModel(page,info,(messages,response,tools)=>{
    const text=messages.at(-1).content;
    calls.push({text,tools:tools.map(t=>t.function.name)});
    const tool=(name,args)=>({index:0,id:'call_0',type:'function',function:{name,arguments:JSON.stringify(args)}});
    if(calls.length===1)return tool('ask_user',{question:'Вставьте данные'});
    if(calls.length===2){
      const table=/table="([0-9a-f]{24})"/.exec(text)?.[1];
      if(table)return tool('read_table',log?{table,contains:'unit 842 '}:{table,start:target,limit:1});
    }
    response.writeHead(200,{'Content-Type':'text/event-stream'});
    for(const [delta,finish_reason] of [[{role:'assistant',content:'Сверка завершена'},null],[{},'stop']])
      response.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
    response.end('data: [DONE]\n\n');
  },async({home,ready})=>{
    await page.getByRole('button',{name:'Настройки',exact:true}).click();
    const settings=page.getByRole('dialog',{name:'Настройки',exact:true});
    await settings.getByText('Изменить',{exact:true}).click();
    await settings.getByLabel(raw?'Читать строки журнала с датой и уровнем по частям':
      log?'Читать блоки text и log по частям':'Читать большие числовые CSV по частям').selectOption('true');
    await settings.getByText('Применить',{exact:true}).click();
    await expect(page.locator('.feed')).toContainText('Настройки применены');
    await ready();
    await page.setViewportSize({width:390,height:780});
    await page.getByLabel('Задача',{exact:true}).fill('Спроси таблицу и прочти запись номер 842');
    await page.getByLabel('Отправить',{exact:true}).click();
    await expect(page.locator('#answer')).toBeEnabled();
    await page.reload();
    await page.locator('#answer').fill(original);
    await expect(page.locator('#answer')).toHaveValue(original);
    await page.locator('#answer').press('Enter');
    await expect(page.locator('.feed')).toContainText('Сверка завершена',{timeout:15000});
    await ready();
    expect(calls.map(c=>c.tools.includes('read_table'))).toEqual([true,true,true]);
    expect(calls[1].text.length).toBeLessThan(512);
    for(const expected of ['Observations','End of observations.',...log?[data.length+' lines']:['1350 records',data[0],data.at(-1)]])
      expect(calls[1].text).toContain(expected);
    expect(calls[1].text).not.toContain(needle);
    expect(calls[2].text.trim()).toContain(target+'\t'+needle);
    expect(calls[2].text).not.toContain(data[target]);
    const folder=join(home,'projects');
    const db=new DatabaseSync(join(folder,readdirSync(folder)[0],'journal.db'),{readOnly:true});
    try{
      const answer=db.prepare("SELECT response FROM interrupts WHERE kind='input'").all();
      expect(answer).toHaveLength(1);
      expect(JSON.parse(answer[0].response).answer===original).toBe(true);
    }finally{db.close()}
  },{script:true});
});
