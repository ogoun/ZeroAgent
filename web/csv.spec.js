import {test, expect} from '@playwright/test';
import {readdirSync,existsSync} from 'node:fs';
import {resolve} from 'node:path';
import {DatabaseSync} from 'node:sqlite';
import {withLocalModel} from './test-model.js';
import {summarize,table} from './csv.js';

test('CSV preserves complete records, quotes and line endings within the byte limit',()=>{
  const head='"id",name\r\n',row='2,"a""b,\rc\nd"\r\n';
  const file=table(head+'1,x\r\n'+row+'3,Ж');
  expect(file.count).toBe(3);
  expect(file.select('2')).toEqual({text:head+row,suffix:'rows-2.csv'});
  expect(file.select('2-3').text).toEqual(head+row+'3,Ж');
  expect(file.select('1-1').text).toEqual(head+'1,x\r\n');
  for(const range of ['0','01','-2','1.5','2-1','1-4','1-','1,2','1e2','1;2']){
    expect(()=>file.select(range)).toThrow();
  }
  const max='a,b\n1,'+'Я'.repeat(4093);
  expect(table(max).select('1').text).toBe(max);
  expect(()=>table(max+'1').select('1')).toThrow('8 КиБ');
});

test('CSV exact value lookup decodes cells, skips headers and preserves matching records',()=>{
  const head='name,id\r\n',first='a,"A,""2"""\r\n',last='"A,""2""","u\nv"';
  const file=table(head+first+'b,A\r\nc,"xA,""2"""\r\n'+last);
  expect(file.select('=A,"2"')).toEqual({text:head+first+last,suffix:'matches.csv'});
  expect(file.select('=A').text).toBe(head+'b,A\r\n');
  for(const query of ['=','=id','=A ','=C','=a,"2"'])expect(()=>file.select(query)).toThrow();
  expect(()=>table(head+'z,1\n'.repeat(3000)).select('=z')).toThrow('8 КиБ');
  expect(()=>table(head+'z,Я\n'.repeat(1700)).select('=z')).toThrow('8 КиБ');
});

test('CSV parses quoted fields, CRLF, missing values and decimal ranges',()=>{
  const text=summarize('"имя, ""A""",x,y\r\n"a,\nb",-4.5,01\r\nb,0.2,002\r\nc,,');
  expect(text).toContain('Строк данных: 3. Столбцов: 3.');
  expect(text).toContain('"x": пустых 1, мин. -4.5, макс. 0.2');
  expect(text).toContain('"y": пустых 1');
  expect(text).not.toContain('002');
  expect(text).not.toContain('a,\nb');
  expect(summarize('code,flag\n9007199254740993,1')).not.toContain('900719925474099');
  for(const sample of ['','name\nv','a,b','a,b\n1,2,3','a,a\n1,2',',b\n1,2','a,b\n1,"x',
    'a,b\n1,"x"y','a,b\n1,x"y','a,b\n\n','a,b\n1,2\n3',','.repeat(33)]) {
    expect(()=>summarize(sample)).toThrow();
  }
});

const marker='only-inside-csv-892';
const body=Buffer.from(['row,site,reading',...Array.from({length:2000},(_,i)=>
  [i,marker,i-15].join(','))].join('\n'));
const choose=async(page,buffer)=>{
  const chooser=page.waitForEvent('filechooser');
  await page.getByLabel('Прикрепить файл').click();
  await (await chooser).setFiles({name:'readings.CSV',mimeType:'text/csv',buffer});
};

for(const mode of ['rows','matches','live'])test('CSV exact records in browser '+mode,async({page},info)=>{
  const live=mode==='live';
  test.skip(live&&!process.env.BFG_TEST_LLAMA);
  test.setTimeout(120000);
  const calls=[],requests=[];
  const file=Buffer.from(body.toString().replace('1444,'+marker+',1429\n','1444,station,3127\n'));
  await withLocalModel(page,info,messages=>{
    calls.push(messages);
    return {index:0,id:'files',type:'function',function:{name:'glob',arguments:'{"pattern":"*.txt"}'}};
  },async({home,cwd,ready})=>{
    await page.setViewportSize({width:360,height:740});
    page.on('request',req=>{if(req.postData())requests.push(req.postData())});
    await choose(page,file);
    const dialog=page.getByRole('dialog',{name:'Вложение CSV'});
    const input=dialog.getByRole('textbox');
    const attach=dialog.getByRole('button',{name:'Приложить строки'});
    await input.fill('7');
    await dialog.getByRole('button',{name:'Отмена'}).click();
    await expect(dialog).toHaveCount(0);
    await expect(page.locator('.composer .attachment')).toHaveCount(0);
    await choose(page,file);
    await input.fill('14-8');
    await expect(attach).toBeDisabled();
    await input.fill('1-2000');
    await expect(attach).toBeDisabled();
    await expect(dialog).toContainText('8 КиБ');
    await input.fill('1445');
    const expected='row,site,reading\n1444,station,3127\n';
    expect(await dialog.locator('pre').textContent()).toBe(expected);
    await input.fill('=not-found');
    await expect(attach).toBeDisabled();
    await expect(dialog).toContainText('Нет совпадений');
    await input.fill('=station');
    expect(await dialog.locator('pre').textContent()).toBe(expected);
    if(mode==='rows')await input.fill('1445');
    expect(await dialog.evaluate(el=>el.scrollWidth<=el.clientWidth)).toBe(true);
    await attach.click();
    const card=page.locator('.composer .attachment');
    await expect(card).toContainText('readings.CSV.'+(mode==='rows'?'rows-1445':'matches')+'.csv');
    await card.locator('summary').click();
    expect(await card.locator('pre').textContent()).toBe(expected);
    await expect(page.getByLabel('Прикрепить файл')).toBeEnabled(); // More files can be added.
    expect(calls).toHaveLength(0);
    const field=page.getByLabel('Задача',{exact:true});
    await field.fill('По приложенному CSV назови значение reading для station. Ответь только числом. Не вызывай инструменты.');
    await field.press('Enter');
    await expect(page.locator('.accepted').last()).toContainText('Текстовое вложение');
    if(live)await expect(page.locator('article.delta').last()).toContainText('3127',{timeout:90000});
    await ready();
    expect(requests.join('\n')).toContain('1444,station,3127');
    expect(requests.join('\n')).not.toContain(marker);
    expect(requests.join('\n')).not.toContain('not-found');
    expect(requests.join('\n')).not.toContain('=station');
    expect(existsSync(resolve(cwd,'readings.CSV'))).toBe(false);
    if(!live){
      expect(calls).toHaveLength(1);
      expect(calls[0].at(-1).content).toContain('1444,station,3127');
      expect(JSON.stringify(calls)).not.toContain(marker);
    }
    const root=resolve(home,'projects');
    const db=new DatabaseSync(resolve(root,readdirSync(root)[0],'journal.db'),{readOnly:true});
    try{
      const events=db.prepare('SELECT kind,payload FROM events').all();
      expect(JSON.stringify(events)).not.toContain(marker);
      const state=JSON.parse(db.prepare('SELECT state FROM snapshots ORDER BY seq DESC LIMIT 1').get().state);
      expect(state.taint).toContain('attachment');
      expect(state.exposure).toMatchObject({private:true,untrusted:true});
      if(live)console.log('csv-exact',JSON.stringify({input:file.length,selected:Buffer.byteLength(expected),
        usage:events.filter(e=>e.kind==='model.usage').map(e=>JSON.parse(e.payload))}));
    }finally{db.close()}
  },{live});
});

for(const live of [false,true])test('CSV summary in browser '+(live?'live':'fixture'),async({page},info)=>{
  test.skip(live&&!process.env.BFG_TEST_LLAMA);
  test.setTimeout(120000);
  const calls=[];
  await withLocalModel(page,info,messages=>{
    calls.push(messages);
    return {index:0,id:'files',type:'function',function:{name:'glob',arguments:'{"pattern":"*.txt"}'}};
  },async({home,cwd,ready})=>{
    await page.setViewportSize({width:390,height:844});
    const field=page.getByLabel('Задача',{exact:true});
    const attachment=page.locator('.attachment');
    const requests=[];
    page.on('request',req=>{if(req.postData())requests.push(req.postData())});
    await choose(page,Buffer.alloc(1048577,65));
    await expect(page.getByRole('alert')).toContainText('1 МиБ');
    await choose(page,Buffer.alloc(10000,65));
    await expect(page.getByRole('alert')).toContainText('заголовков');
    await choose(page,body);
    const dialog=page.getByRole('dialog',{name:'Вложение CSV'});
    await expect(dialog).toContainText('2000 строк данных');
    await page.keyboard.press('Escape');
    await expect(dialog).toHaveCount(0);
    await expect(page.getByLabel('Прикрепить файл')).toBeEnabled();
    await expect(attachment).toHaveCount(0);
    await choose(page,body);
    await dialog.getByRole('button',{name:'Приложить сводку'}).click();
    await expect(attachment).toContainText('readings.CSV.summary.txt');
    await attachment.locator('summary').click();
    await expect(attachment.locator('pre')).toHaveText(summarize(body.toString()));
    await expect(attachment).not.toContainText(marker);
    expect(await page.locator('.composer').evaluate(e=>e.scrollWidth<=e.clientWidth)).toBe(true);
    expect(calls).toHaveLength(0);
    await field.fill('По приложенной сводке CSV назови количество строк данных и максимум reading. Дай только два числа через пробел без пояснений. Не вызывай инструменты.');
    await field.press('Enter');
    await expect(page.locator('.accepted').last()).toContainText('Текстовое вложение');
    if(live)await expect(page.locator('article.delta').last()).toContainText('2000 1984',{timeout:90000});
    await ready();
    if(!live){
      expect(calls).toHaveLength(1);
      expect(calls[0].at(-1).content).toContain('Строк данных: 2000.');
      expect(JSON.stringify(calls)).not.toContain(marker);
    }
    expect(requests.join('\n')).not.toContain(marker);
    expect(existsSync(resolve(cwd,'readings.CSV'))).toBe(false);
    const folder=resolve(home,'projects');
    const db=new DatabaseSync(resolve(folder,readdirSync(folder)[0],'journal.db'),{readOnly:true});
    try{
      const events=db.prepare('SELECT kind,payload FROM events').all();
      expect(JSON.stringify(events)).not.toContain(marker);
      const state=JSON.parse(db.prepare('SELECT state FROM snapshots ORDER BY seq DESC LIMIT 1').get().state);
      expect(state.taint).toContain('attachment');
      expect(state.exposure).toMatchObject({private:true,untrusted:true});
      if(live)console.log('csv-summary',JSON.stringify({input:body.length,summary:Buffer.byteLength(summarize(body.toString())),
        usage:events.filter(e=>e.kind==='model.usage').map(e=>JSON.parse(e.payload))}));
    }finally{db.close()}
  },{live});
});
