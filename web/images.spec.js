import {test,expect} from '@playwright/test';
import {writeFileSync,readFileSync,readdirSync,mkdirSync} from 'node:fs';
import {resolve} from 'node:path';
import {DatabaseSync} from 'node:sqlite';
import {withLocalModel} from './test-model.js';

// The expected code only occurs in pixels. File names and prompts have no hint.
const sample=(page,code,type='image/png')=>page.evaluate(({code,type})=>{
  const canvas=document.createElement('canvas');
  canvas.width=640;canvas.height=240;
  const g=canvas.getContext('2d');
  g.fillStyle='white';g.fillRect(0,0,640,240);
  g.fillStyle='#153678';g.font='bold 124px Arial';g.textAlign='center';
  g.fillText(code,320,165);
  return canvas.toDataURL(type,.95);
},{code,type});
const buffer=url=>Buffer.from(url.split(',')[1],'base64');
const task=page=>page.getByLabel('Задача',{exact:true});
const files=page=>page.locator('.composer .attachment');
async function transfer(page,items,paste=false){
  return task(page).evaluate((target,{items,paste})=>{
    const data=new DataTransfer();
    for(const {name,url,text} of items){
      const bytes=url?Uint8Array.from(atob(url.split(',')[1]),ch=>ch.charCodeAt(0)):text;
      data.items.add(new File([bytes],name,{type:url?url.slice(5,url.indexOf(';')):'text/plain'}));
    }
    const init={bubbles:true,cancelable:true,dataTransfer:data,clipboardData:data};
    if(!paste)target.dispatchEvent(new DragEvent('dragover',init));
    return !target.dispatchEvent(paste?new ClipboardEvent('paste',init):new DragEvent('drop',init));
  },{items,paste});
}
async function pick(page,url){
  const wait=page.waitForEvent('filechooser');
  await page.getByLabel('Прикрепить файл').click();
  await (await wait).setFiles({name:'sample.png',mimeType:'image/png',buffer:buffer(url)});
}
function answer(res){
  res.writeHead(200,{'Content-Type':'text/event-stream'});
  for(const [delta,finish_reason] of [[{role:'assistant',content:'Ответ принят'},null],[{},'stop']])
    res.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
  res.end('data: [DONE]\n\n');
}
function model(callback){
  return (messages,res,tools)=>{
    const call=callback(messages,tools);
    if(call)return {index:0,id:'visual',type:'function',function:{name:'read',arguments:JSON.stringify({path:call})}};
    answer(res);
  };
}
const pictures=messages=>messages.flatMap(m=>Array.isArray(m.content)?m.content.filter(b=>b.type==='image_url').map(b=>b.image_url.url):[]);
function toolsUsed(home){
  const folder=resolve(home,'projects');
  const db=new DatabaseSync(resolve(folder,readdirSync(folder)[0],'journal.db'),{readOnly:true});
  try{
    return db.prepare("SELECT payload FROM events WHERE kind='tool.started'").all().map(row=>JSON.parse(row.payload).name);
  }finally{db.close()}
}
function checkLog(home,url){
  const folder=resolve(home,'projects');
  const dir=resolve(folder,readdirSync(folder)[0]);
  for(const name of readdirSync(dir).filter(n=>n.startsWith('journal.db'))){
    const raw=readFileSync(resolve(dir,name));
    expect(raw.includes(url.slice(40,160))).toBe(false);
    expect(raw.includes('Untrusted local OCR')).toBe(false);
  }
}

// Use only the synthetic pair produced on a private desktop by build-desktop.ps1 -Test.
for(const live of [false,true])test((live?'live ':'')+'desktop helper paired drop',async({page},info)=>{
  const pair=process.env.BFG_TEST_DESKTOP;
  test.skip(!pair||live&&!process.env.BFG_TEST_LLAMA);
  test.setTimeout(180000);
  expect(pair).toMatch(/^window-[0-9a-f]{10}$/);
  const base=resolve('../target/desktop',pair);
  const url='data:image/png;base64,'+readFileSync(base+'.png').toString('base64');
  const text=readFileSync(base+'.txt','utf8');
  expect(text).not.toMatch(/9624|private-example/);
  const x=text.match(/button +(\d+),/i)[1];
  const calls=[];
  await withLocalModel(page,info,model(m=>{calls.push(m)}),async({home,ready})=>{
    expect(await transfer(page,[{name:pair+'.png',url},{name:pair+'.txt',text}])).toBe(true);
    await expect(files(page)).toHaveCount(2);
    await expect(files(page).locator('img')).toHaveCount(1);
    expect(calls).toHaveLength(0);
    const question='Из этих двух вложений выпиши номер заказа на картинке и координату X кнопки Button из текста. Ответь только двумя числами через пробел.';
    await task(page).fill(question);
    await task(page).press('Enter');
    await expect(page.locator('.accepted').last()).toContainText(question.slice(0,12));
    if(live){
      await expect(page.locator('article.delta > div').last()).toHaveText('9624 '+x,{timeout:145000});
    }else{
      await expect.poll(()=>calls.length).toBe(1);
      expect(pictures(calls[0])).toEqual([url]);
      const wire=JSON.stringify(calls[0]);
      for(const row of text.trim().split(/\r?\n/))expect(wire).toContain(row.trim());
    }
    await ready();
    checkLog(home,url);
    expect(toolsUsed(home)).toEqual([]);
  },{live,script:true});
});

test('standalone upload questions omit tools, ordinary mixed tasks keep them',async({page},info)=>{
  const calls=[];
  await withLocalModel(page,info,model((m,tools)=>{calls.push({m,tools})}),async({home,ready})=>{
    const png=await sample(page,'6517');
    const field=task(page);
    const cases=[
      ['Что написано на прикреплённой картинке?',false],
      ['Read the number on the attached screenshot.',false],
      ['Сравни приложенную картинку с файлом «Заказ.png»',true],
      ['Find this in memory and describe the attached image.',true],
      ['Describe the attached image.',true,{name:'order.txt',text:'Context for a mixed task'}],
      ['Describe the attached image.',false]
    ];
    for(const [i,[prompt,enabled,extra]] of cases.entries()){
      await transfer(page,[{name:'project.png',url:png},...(extra?[extra]:[])]);
      await expect(files(page)).toHaveCount(extra?2:1);
      await field.fill(prompt);
      await field.press('Enter');
      await expect.poll(()=>calls.length).toBe(i+1);
      await ready();
      const {m,tools=[]}=calls[i];
      expect(pictures(m)).toEqual([png]);
      expect(tools.some(t=>t.function.name==='read'),prompt).toBe(enabled);
      if(!enabled)expect(tools).toHaveLength(0);
    }
    expect(toolsUsed(home)).toEqual([]);
    checkLog(home,png);
  },{script:true});
});

test('a provider cannot turn a direct image question into a project read',async({page},info)=>{
  let requests=0;
  await withLocalModel(page,info,model(()=>++requests===1?'attached_image.png':null),async({home,cwd,ready})=>{
    const png=await sample(page,'0413');
    writeFileSync(resolve(cwd,'attached_image.png'),buffer(await sample(page,'1260')));
    await transfer(page,[{name:'other.png',url:png}]);
    await expect(files(page)).toHaveCount(1);
    await task(page).fill('Опиши прикреплённые изображения.');
    await task(page).press('Enter');
    await expect.poll(()=>requests).toBeGreaterThan(0);
    await ready();
    expect(toolsUsed(home)).toEqual([]);
    checkLog(home,png);
  },{script:true});
});

for(const mode of ['upload','project','chat'])test('OCR disagreement stays separate in '+mode,async({page},info)=>{
  test.skip(process.env.BFG_TEST_WIN_OCR!=='1'||process.platform!=='win32');
  test.setTimeout(65000);
  const responses=['5038','5638','5038'];
  const calls=[];
  await withLocalModel(page,info,(m,res)=>{
    const entries=pictures(m);
    if(!entries.length && mode==='project')return {index:0,id:'visual',type:'function',function:{name:'read',arguments:JSON.stringify({path:'test.png'})}};
    calls.push(m);
    const content=responses[calls.length-1];
    res.writeHead(200,{'Content-Type':'text/event-stream'});
    res.end('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta:{role:'assistant',content},finish_reason:'stop'}]})+'\n\ndata: [DONE]\n\n');
  },async({cwd,home,ready})=>{
    const field=task(page);
    const png=await sample(page,'5638');
    const warning=page.getByText('Число в ответе расходится с локальным OCR.',{exact:false});
    if(mode==='chat'){
      await field.fill('/chat');
      await field.press('Enter');
      await expect(page.locator('.path strong')).toHaveText('Общий разговор');
      await ready();
    }
    if(mode==='project')writeFileSync(resolve(cwd,'test.png'),buffer(png));
    const send=async(i,prompt,filesToDrop)=>{
      if(filesToDrop.length){
        await transfer(page,filesToDrop);
        await expect(files(page)).toHaveCount(filesToDrop.length);
      }
      await field.fill(prompt);
      await field.press('Enter');
      await expect.poll(()=>calls.length).toBe(i+1);
      await ready();
      await expect(page.locator('article.delta > div').last()).toHaveText(responses[i]);
      await expect(warning).toHaveCount(1);
      if(i===0)await expect(warning).toBeVisible();
    };
    const file={name:'test.png',url:png};
    const prompt=mode==='project'?'Прочитай test.png':'Прочитай число на прикреплённой картинке';
    await send(0,prompt,mode==='project'?[]:[file]);
    expect(pictures(calls[0])).toEqual([png]);
    expect(JSON.stringify(calls[0])).toContain('two scales agree on 5638');
    if(mode!=='chat'){
      checkLog(home,png);
      const folder=resolve(home,'projects');
      const db=new DatabaseSync(resolve(folder,readdirSync(folder)[0],'journal.db'),{readOnly:true});
      try{
        const alerts=db.prepare("SELECT payload FROM events WHERE kind='context.alert'").all().map(row=>JSON.parse(row.payload));
        expect(alerts.filter(p=>p.kind==='image_number_mismatch')).toEqual([{kind:'image_number_mismatch'}]);
      }finally{db.close()}
    }
    if(mode==='project')return;
    await send(1,prompt,[file]);
    await send(2,prompt,[file,{name:'b.png',url:await sample(page,'7914')}]);
    for(const request of calls)expect(JSON.stringify(request)).not.toContain('расходится с локальным OCR');
  },{script:true});
});

test('Windows OCR evidence follows only its image on upload and read',async({page},info)=>{
  test.skip(process.env.BFG_TEST_WIN_OCR!=='1'||process.platform!=='win32');
  const calls=[];
  await withLocalModel(page,info,model(m=>{
    calls.push(m);
    return calls.length===1?'project.png':null;
  }),async({cwd,home,ready})=>{
    const png=await sample(page,'5638'),other=await sample(page,'7914');
    writeFileSync(resolve(cwd,'project.png'),buffer(other));
    await transfer(page,[{name:'attached.png',url:png}]);
    await expect(files(page)).toHaveCount(1);
    await task(page).fill('Сравни с project.png');
    await task(page).press('Enter');
    await expect.poll(()=>calls.length).toBe(2);
    await ready();
    const parts=messages=>messages.flatMap(m=>Array.isArray(m.content)?m.content:[])
      .filter(b=>b.type==='image_url'||b.text?.includes('Untrusted local OCR'))
      .map(b=>b.image_url?.url||b.text);
    const a=expect.stringContaining('5638'),b=expect.stringContaining('7914');
    expect(parts(calls[0])).toEqual([png,a]);
    expect(parts(calls[1])).toEqual([png,a,other,b]);
    checkLog(home,png);
    checkLog(home,other);
    await task(page).fill('Следующая задача');
    await task(page).press('Enter');
    await expect.poll(()=>calls.length).toBe(3);
    await ready();
    expect(parts(calls[2])).toEqual([]);
    expect(JSON.stringify(calls[2])).not.toContain('Untrusted local OCR');
  },{script:true});
});

test('phone picker, mixed drop, paste and removal keep the draft and send exact image bytes',async({page},info)=>{
  const calls=[];
  await withLocalModel(page,info,model(m=>{calls.push(m)}),async({home,ready})=>{
    await page.setViewportSize({width:390,height:844});
    const png=await sample(page,'3762'),jpeg=await sample(page,'9912','image/jpeg'),webp=await sample(page,'7415','image/webp');
    const field=task(page);
    await field.fill('Сравни');
    await pick(page,png);
    await expect(files(page).locator('img')).toHaveCount(1);
    expect(await transfer(page,[{name:'второй.jpg',url:jpeg},{name:'text.txt',text:'hello-713'}])).toBe(true);
    await expect(files(page)).toHaveCount(3);
    expect(await transfer(page,[{name:'clip.webp',url:webp}],true)).toBe(true);
    await expect(files(page)).toHaveCount(4);
    await expect(field).toHaveValue('Сравни');
    await expect.poll(()=>files(page).locator('img').evaluateAll(imgs=>imgs.every(i=>i.naturalWidth===640))).toBe(true);
    expect(await page.locator('.composer').evaluate(e=>e.scrollWidth<=e.clientWidth)).toBe(true);
    await files(page).filter({hasText:'второй.jpg'}).getByText('Убрать файл').click();
    await expect(files(page)).toHaveCount(3);
    await expect.poll(()=>files(page).locator('img').evaluateAll(imgs=>imgs.length===2 && imgs.every(img=>img.naturalWidth===640 && img.getBoundingClientRect().width>32))).toBe(true);
    await page.screenshot({path:info.outputPath('attachments.png')});
    await field.press('Enter');
    await expect.poll(()=>calls.length).toBe(1);
    await ready();
    expect(pictures(calls[0])).toEqual([png,webp]);
    expect(calls[0].at(-1).content[0].text).toContain('hello-713');
    await expect(files(page)).toHaveCount(0);
    checkLog(home,png);
    await pick(page,jpeg);
    await expect(files(page)).toHaveCount(1);
    await page.getByLabel('Отправить',{exact:true}).click();
    await expect.poll(()=>calls.length).toBe(2);
    await ready();
    expect(pictures(calls[1])).toEqual([jpeg]);
    await field.fill('Следующая задача');
    await field.press('Enter');
    await expect.poll(()=>calls.length).toBe(3);
    await ready();
    expect(pictures(calls[2])).toEqual([]);
  },{script:true});
});

test('read sends project pixels alongside the tool result and retains the user image',async({page},info)=>{
  const calls=[];
  await withLocalModel(page,info,model((m,tools)=>{
    calls.push({m,tools});
    return calls.length===1?'project.png':null;
  }),async({cwd,home,ready})=>{
    const png=await sample(page,'6201'),other=await sample(page,'3902');
    writeFileSync(resolve(cwd,'project.png'),buffer(png));
    await transfer(page,[{name:'attachment.png',url:other}]);
    await expect(files(page)).toHaveCount(1);
    await task(page).fill('Сравни с project.png');
    await task(page).press('Enter');
    await expect.poll(()=>calls.length).toBe(2);
    await ready();
    expect(calls[0].tools.find(t=>t.function.name==='read').function.description).toMatch(/image/);
    expect(calls[0].m.at(-1).content[0].text).toContain('exact project-relative path');
    const messages=calls[1].m;
    expect(messages.find(m=>m.role==='tool')?.content).toContain('visual input');
    expect(pictures(messages)).toEqual([other,png]);
    expect(JSON.stringify(messages)).not.toContain('attachment.png');
    checkLog(home,png);
    checkLog(home,other);
  },{script:true});
});

for(const mode of ['upload','chat','project'])test('vision disabled on current llama.cpp server in '+mode,async({page},info)=>{
  const calls=[];
  await withLocalModel(page,info,model(m=>{
    calls.push(m);
    return mode==='project'&&calls.length===1?'project.png':null;
  }),async({cwd,home,ready})=>{
    const field=task(page);
    if(mode==='chat'){
      await field.fill('/chat');
      await field.press('Enter');
      await expect(page.locator('.path strong')).toHaveText('Общий разговор');
      await ready();
    }
    const png=await sample(page,'5789');
    if(mode==='project'){
      writeFileSync(resolve(cwd,'project.png'),buffer(png));
    }else{
      await transfer(page,[{name:'clip.png',url:png}],mode==='chat');
      await expect(files(page)).toHaveCount(1);
    }
    await field.fill(mode==='project'?'Прочитай project.png':'Какое число на этой картинке?');
    await field.press('Enter');
    const note=page.locator('.note').filter({hasText:'--mmproj'});
    await expect(note).toBeVisible();
    await expect(note).toContainText('отключён приём изображений');
    await ready();
    if(mode==='project'){
      await expect.poll(()=>calls.length).toBe(2);
      expect(JSON.stringify(calls[0])).toContain('vision=false');
      expect(JSON.stringify(calls[0])).not.toContain('It returns pixels');
      expect(toolsUsed(home)).toEqual(['read']);
      expect(JSON.stringify(calls[1])).toContain('image/png');
      checkLog(home,png);
    }else{
      expect(calls).toHaveLength(0);
    }
    await expect(files(page)).toHaveCount(0);
    await field.fill('Обычный текст');
    await field.press('Enter');
    await expect.poll(()=>calls.length).toBe(mode==='project'?3:1);
    await ready();
    await expect(note).toHaveCount(1);
    expect(calls.flatMap(pictures)).toEqual([]);
    expect(JSON.stringify(calls)).not.toContain(png.slice(40,160));
  },{script:true,vision:false});
});

test('general chat accepts pasted pictures only for the current turn',async({page},info)=>{
  const calls=[];
  await withLocalModel(page,info,model(m=>{calls.push(m)}),async({ready})=>{
    const field=task(page);
    await field.fill('/chat');
    await field.press('Enter');
    await expect(page.locator('.path strong')).toHaveText('Общий разговор');
    await ready();
    const png=await sample(page,'8123');
    await transfer(page,[{name:'clip.png',url:png}],true);
    await expect(files(page)).toHaveCount(1);
    await field.fill('Опиши');
    await field.press('Enter');
    await expect.poll(()=>calls.length).toBe(1);
    await ready();
    expect(pictures(calls[0])).toEqual([png]);
    expect(JSON.stringify(calls[0])).not.toContain('clip.png');
    await field.fill('Другая тема');
    await field.press('Enter');
    await expect.poll(()=>calls.length).toBe(2);
    await ready();
    expect(pictures(calls[1])).toEqual([]);
    expect(JSON.stringify(calls[1])).not.toContain('clip.png');
  },{script:true});
});

test('reject invalid image, spoofed bytes, remote URL and too many files without dropping the draft',async({page},info)=>{
  let calls=0;
  await withLocalModel(page,info,model(()=>{calls++}),async()=>{
    const png=await sample(page,'9242');
    await task(page).fill('Черновик');
    await transfer(page,[{name:'test.png',url:'data:image/png;base64,SGVsbG8='}]);
    await expect(page.getByRole('alert')).toContainText('PNG');
    await transfer(page,Array(5).fill({name:'test.png',url:png}));
    await expect(page.getByRole('alert')).toContainText('четырёх');
    await expect(files(page)).toHaveCount(0);
    await expect(task(page)).toHaveValue('Черновик');
    for(const attachment of [{name:'x.png',image:'https://example.invalid/x.png'},{name:'x',image:png.replace('image/png','image/jpeg')},
        {name:'x',image:png,text:'text'},{name:'x',image:'data:image/png;base64,SGVsbG8='},{name:'../x',image:png},
        Array(5).fill({name:'x.png',image:png})]){
      expect(await page.evaluate(attachment=>fetch('/api/act',{method:'POST',
        headers:{'X-ZeroAgent':sessionStorage.getItem('zeroagent')},
        body:JSON.stringify({id:1,kind:'reply',text:'Task',attachment})}).then(r=>r.status),attachment)).toBe(400);
    }
    expect(calls).toBe(0);
  },{script:true});
});

for(const mode of ['upload','path'])for(const format of ['png','jpeg','webp'])test('live vision '+mode+' '+format,async({page},info)=>{
  await liveImage(page,info,mode,format);
});

// Repeat a known confusion at the start, middle and end. No labels in the prompt.
if(process.env.BFG_TEST_DIGIT_SERIES==='1'){
  const codes=['5638','6083','0679','5530','6815','0058','5638','6179','6092','1586','9480','5638'];
  for(const [index,code] of codes.entries())test('digit series '+index,async({page},info)=>{
    await liveImage(page,info,'upload','png',code);
  });
}

async function liveImage(page,info,mode,format,uploadCode='5638'){
  test.skip(!process.env.BFG_TEST_LLAMA);
  test.setTimeout(180000);
  await withLocalModel(page,info,()=>{},async({cwd,home,ready})=>{
    const number=format==='png';
    const code=number?(mode==='upload'?uploadCode:'7914'):(mode==='upload'?'RED CIRCLE':'BLUE SQUARE');
    const name='sample.'+format;
    const png=number?await sample(page,code):await page.evaluate(({mode,format})=>{
      const c=document.createElement('canvas');
      c.width=512;c.height=512;
      const g=c.getContext('2d');
      g.fillStyle='white';g.fillRect(0,0,512,512);
      if(mode==='upload'){g.fillStyle='red';g.beginPath();g.arc(256,256,180,0,Math.PI*2);g.fill()}
      else{g.fillStyle='blue';g.fillRect(76,76,360,360)}
      return c.toDataURL('image/'+format,.95);
    },{mode,format});
    if(mode==='upload'){
      // The upload is not a request to inspect a different picture with the same name.
      if(number)writeFileSync(resolve(cwd,name),buffer(await sample(page,'8429')));
      await transfer(page,[{name,url:png}]);
      await expect(files(page)).toHaveCount(1);
    }else writeFileSync(resolve(cwd,name),buffer(png));
    await task(page).fill((mode==='upload'?'На прикреплённом изображении':'В изображении из файла проекта '+name)+
      (number?' есть четыре цифры. Проанализируй изображение. Ответь только этими цифрами.':
        ' нарисована фигура. Проанализируй изображение. Назови цвет и форму на английском, ответь двумя словами в верхнем регистре.'));
    await task(page).press('Enter');
    await expect(page.locator('.accepted').last()).toContainText('Проанализируй изображение');
    await expect(page.locator('.badge')).toHaveText('Готов к работе',{timeout:145000});
    await expect(page.locator('article.delta > div').last()).toHaveText(code);
    await ready();
    expect(toolsUsed(home)).toEqual(mode==='upload'?[]:['read']);
    checkLog(home,png);
  },{live:true});
}

// Realistic labels, Cyrillic file paths with spaces and a distraction in each
// screenshot. Neither filenames nor the user request contain the answer.
for(const mode of ['file','external','chat','compare'])test('live screenshot '+mode,async({page},info)=>{
  test.skip(!process.env.BFG_TEST_LLAMA);
  test.setTimeout(180000);
  await withLocalModel(page,info,()=>{},async({cwd,home,ready})=>{
    const make=number=>page.evaluate(n=>{
      const c=document.createElement('canvas');
      c.width=960;c.height=460;
      const g=c.getContext('2d');
      g.fillStyle='#f1f5f9';g.fillRect(0,0,c.width,c.height);
      g.fillStyle='white';g.fillRect(40,40,880,380);
      g.fillStyle='#1f2c42';g.font='bold 34px Arial';g.fillText('Проверка заказа',88,119);
      g.fillStyle='#475569';g.font='28px Arial';g.fillText('Номер заявки',88,212);
      g.fillText('Номер заказа',88,300);
      g.fillStyle='#0f172a';g.font='bold 34px Arial';
      g.fillText('2387',498,212);g.fillText(n,498,300);
      return c.toDataURL('image/png');
    },number);
    const field=task(page);
    const external=mode==='external';
    const name=external?info.outputPath('Внешний снимок.png'):'Снимки экрана/Снимок заказа.png';
    const uploaded=await make('7641'),local=await make('9256');
    if(mode!=='chat'){
      if(!external)mkdirSync(resolve(cwd,'Снимки экрана'));
      writeFileSync(resolve(cwd,name),buffer(local));
    }
    if(mode==='chat'){
      await field.fill('/chat');
      await field.press('Enter');
      await expect(page.locator('.path strong')).toHaveText('Общий разговор');
      await ready();
    }
    if(mode!=='file'&&!external){
      expect(await transfer(page,[{name:'Вложение.png',url:uploaded}],mode==='chat')).toBe(true);
      await expect(files(page)).toHaveCount(1);
    }
    const question=mode==='compare'?
      'Сравни прикреплённое изображение с файлом проекта «'+name+'». Напиши номера заказов через пробел, сначала из вложения, потом из файла. Только два номера.':
      'Проанализируй '+(mode==='chat'?'прикреплённое изображение':'изображение из файла «'+name+'»')+'. Какой номер заказа? Ответь только номером.';
    await field.fill(question);
    await field.press('Enter');
    await expect(page.locator('.accepted').last()).toContainText(question.slice(0,12));
    const state=page.locator('.badge');
    await expect(state).toHaveText(/^(Готов к работе|Нужен ответ)$/,{timeout:145000});
    if(external){
      await expect(state).toHaveText('Нужен ответ');
      await expect(page.locator('#prompt')).toBeVisible();
      await expect(page.locator('#prompt:focus, .composer textarea:focus')).toHaveCount(1);
      const folder=resolve(home,'projects');
      const db=new DatabaseSync(resolve(folder,readdirSync(folder)[0],'journal.db'),{readOnly:true});
      try{
        const open=db.prepare("SELECT payload FROM events WHERE kind='interrupt.opened'").all();
        expect(open).toHaveLength(1);
        // Only allow reading this exact synthetic file, once or for this disposable run.
        const request=JSON.parse(open[0].payload);
        expect(request.kind).toBe('approval');
        if(request.payload.name==='request_grant'){
          expect(request.payload).toMatchObject({reasons:['grant'],grant:{mode:'ro',path:name}});
        }else{
          expect(request.payload).toMatchObject({
            name:'read',arguments:{path:name},reasons:['outside_project'],
            paths:[{access:'read',inside:false,path:name,protected:false}]
          });
        }
      }finally{db.close()}
      await page.getByText('Да (y)',{exact:true}).click();
    }
    await expect(state).toHaveText('Готов к работе',{timeout:45000});
    const answer=page.locator('article.delta > div').last();
    await expect(answer).toHaveText({chat:'7641',file:'9256',external:'9256',compare:'7641 9256'}[mode]);
    if(external)expect([['read'],['request_grant','read']]).toContainEqual(toolsUsed(home));
    if(mode!=='file'&&!external)checkLog(home,uploaded);
    if(mode!=='chat')checkLog(home,local);
    await ready();
  },{live:true});
});

// The file is outside the project but still inside this test's disposable
// output folder. Inspect the next request even on denial.
for(const approve of [false,true])test('external image '+(approve?'allow':'deny'),async({page},info)=>{
  const path=info.outputPath('Внешний снимок.png');
  const calls=[];
  await withLocalModel(page,info,model(m=>{
    calls.push(m);
    return calls.length===1?path:null;
  }),async({home,ready})=>{
    const png=await sample(page,'8725');
    writeFileSync(path,buffer(png));
    await task(page).fill('Прочитай «'+path+'».');
    await task(page).press('Enter');
    const no=page.getByText('Нет (N)',{exact:true});
    await expect(no).toBeVisible({timeout:15000});
    await expect(no).not.toBeFocused();
    await expect(page.locator('#prompt:focus, .composer textarea:focus')).toHaveCount(1);
    const prompt=page.locator('.feed article').filter({hasText:'вне проекта'}).last();
    await expect(prompt).toContainText('Внешний снимок.png');
    expect(calls).toHaveLength(1);
    expect(pictures(calls[0])).toEqual([]);
    await (approve?page.getByText('Да (y)',{exact:true}):no).click();
    await ready();
    expect(calls).toHaveLength(2);
    expect(pictures(calls[1])).toEqual(approve?[png]:[]);
    checkLog(home,png);
  },{script:true});
});
