import {test,expect} from '@playwright/test';
import {DatabaseSync} from 'node:sqlite';
import {spawnSync} from 'node:child_process';
import {createHash} from 'node:crypto';
import {readdirSync,readFileSync,writeFileSync} from 'node:fs';
import {resolve} from 'node:path';
import {withLocalModel} from './test-model.js';

function batch(res,names,answer='Проверка завершена') {
  const calls=names.map((name,index)=>typeof name==='object'?{...name,index}:{index,id:name,type:'function',
    function:{name:'bash',arguments:JSON.stringify({cmd:'echo '+name})}});
  res.writeHead(200,{'Content-Type':'text/event-stream'});
  const data=calls.length ? [[{role:'assistant',content:null},null],[{tool_calls:calls},null],[{},'tool_calls']]
    : [[{role:'assistant',content:answer},null],[{},'stop']];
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
      actions:rows.filter(r=>r.kind==='tool.started').map(r=>JSON.parse(r.payload).decision?.action),
      log:log.map(r=>JSON.parse(r.payload))};
  }finally{db.close()}
}
async function start(page,text){
  await page.getByLabel('Задача',{exact:true}).fill(text);
  await page.getByLabel('Отправить',{exact:true}).click();
}

for(const when of ['before','live','prompt','confirm','download'])test('node task mode · '+when,async({page},info)=>{
  test.setTimeout(65000);
  const replies=[], mode=page.getByLabel('Режим работы');
  const btn=name=>page.getByRole('button',{name,exact:true});
  const marker=info.outputPath('marker');
  const win=process.platform==='win32';
  const put=v=>win?"[IO.File]::WriteAllText('"+marker.replaceAll("'","''")+"','"+v+"')":
    "printf %s "+v+" > '"+marker.replaceAll("'","'\\''")+"'";
  const turns=[];
  await withLocalModel(page,info,(messages,res,tools)=>{turns.push({messages,tools});replies.push(res)},async({cwd,home,ready})=>{
    const worker=(args,input)=>spawnSync(process.env.BFG_TEST_BIN||'bfg',['operator',...args],{
      cwd,input,windowsHide:true,timeout:20000,env:{...process.env,ZA_HOME:info.outputPath('worker')}
    }).status;
    const opening=page.waitForRequest(r=>r.url().endsWith('/api/operators'));
    await btn('Узлы').click();
    const {id}=(await opening).postDataJSON();
    const api=op=>page.evaluate(async({id,op})=>(await fetch('/api/operators',{
      method:'POST',headers:{'X-ZeroAgent':sessionStorage.getItem('zeroagent')},body:JSON.stringify({id,op})
    })).json(),{id,op});
    const addr=(await page.getByText(/Приём включён/).textContent()).split(' · ')[1];
    const {invitation}=await api({action:'invite',name:'lab'});
    expect(worker(['join','--agent',addr],invitation)).toBe(0);
    const tick=()=>expect(worker(['run','--once'])).toBe(0);
    tick();
    if(when==='confirm'){
      const {revision}=await api({action:'list'});
      await api({action:'manage',revision,edit:{kind:'override',names:['lab'],mode:'confirm'}});
    }
    await page.keyboard.press('Escape');
    if(when==='before'||when==='confirm'||when==='download'){
      await mode.selectOption('unattended');
      await expect(mode).toHaveValue('unattended');
    }
    await start(page,when==='download'?'Скачай резервную копию с узла lab в проект':'Создай тестовый файл на узле lab');
    await expect.poll(()=>replies.length).toBe(1);
    if(when==='live')await mode.selectOption('unattended');
    await expect(mode).toHaveValue(when==='prompt'?'auto':'unattended');
    if(when==='download'){
      const path='backups/snapshot.bin', dest=resolve(cwd,path);
      const bytes=Buffer.alloc(131093,0xab);
      const digest=createHash('sha256').update(bytes).digest('hex');
      expect(turns[0].tools.find(t=>t.function.name==='operator_task').function.parameters.properties.action.enum).toContain('download');
      for(let i=0;i<2;i++){
        writeFileSync(marker,i?'changed':bytes);
        batch(replies[i],[{id:'copy'+i,type:'function',function:{name:'operator_task',
          arguments:JSON.stringify({node:'lab',action:'download',remote_path:marker,path})}}]);
        await expect.poll(()=>{
          if(replies.length===i+1)tick();
          return replies.length;
        },{timeout:20000,intervals:[300,650]}).toBe(i+2);
        const result=turns[i+1].messages.at(-1).content;
        if(!i){
          expect(result).toContain(digest);
          expect(result).toContain(path);
          expect(result).toContain(String(bytes.length));
          expect(result).not.toContain(bytes.toString('base64').slice(0,40));
        }else expect(result).toMatch(/not overwritten|NEW file/);
        expect(readFileSync(dest).equals(bytes)).toBe(true);
      }
      batch(replies.at(-1),[]);
      await ready();
      expect(inspect(home).prompts).toBe(0);
      return;
    }
    for(let i=0;i<3;i++){
      const command=put('step'+i);
      if(when==='confirm'||i===2){
        if(i===2){
          await page.reload();
          await expect(mode).toHaveValue('unattended');
          await mode.selectOption('auto');
          await expect(mode).toHaveValue('auto');
        }
        await page.getByLabel('Задача',{exact:true}).fill('черновик');
      }
      batch(replies[i],[{id:'node'+i,type:'function',function:{name:'operator_task',
        arguments:JSON.stringify({node:'lab',action:'command',command})}}]);
      if(when==='confirm'||i===2){
        await expect(btn('Нет (N)')).toBeVisible();
        await expect(mode).toHaveValue(i===2?'auto':'unattended');
        const card=page.locator('.answer');
        if(when==='confirm'){
          await expect(card).toContainText('узла или группы');
          await expect(card.locator('summary')).toHaveCount(0);
        }
        await btn('Нет (N)').click();
        await expect.poll(()=>replies.length).toBe(i+2);
        break;
      }
      if(when==='prompt'&&i===0){
        await page.locator('.answer summary').click();
        await btn('Не спрашивать в этом диалоге').click();
      }
      await expect.poll(async()=>{
        if(await btn('Нет (N)').isVisible())return 'approval';
        if(replies.length===i+1)tick();
        return replies.length;
      },{timeout:20000,intervals:[300,650]}).toBe(i+2);
      expect(readFileSync(marker,'utf8')).toBe('step'+i);
    }
    batch(replies.at(-1),[]);
    await ready();
    expect(inspect(home).prompts).toBe(when==='prompt'?2:1);
  },{script:true,operatorListen:'127.0.0.1:0'});
});

test('switch a running task in both directions without restarting the model or sending the draft',async({page},info)=>{
  test.setTimeout(50000);
  const outside=info.outputPath('outside.txt');
  writeFileSync(outside,'OUTSIDE_FIXTURE_271');
  const requests=[];
  const mode=page.getByLabel('Режим работы');
  const draft=page.getByLabel('Задача',{exact:true});
  await withLocalModel(page,info,(messages,res)=>{
    requests.push({messages,res});
    if(requests.length>2)batch(res,[]);
  },async({ready,home})=>{
    await mode.selectOption('ask');
    await expect(mode).toHaveValue('ask');
    await start(page,'Проверь данные и команды.');
    await expect.poll(()=>requests.length).toBe(1);
    await page.setViewportSize({width:390,height:780});
    await expect(page.locator('.steering select')).toBeVisible();
    await expect(mode.locator('option')).toHaveCount(4);
    await draft.fill('НЕОТПРАВЛЕННЫЙ_ТЕКСТ');
    await mode.selectOption('unattended');
    await expect(mode).toHaveValue('unattended');
    await expect(draft).toHaveValue('НЕОТПРАВЛЕННЫЙ_ТЕКСТ');
    expect(await page.locator('.tools.steering').evaluate(n=>n.scrollWidth<=n.clientWidth)).toBe(true);
    await page.reload();
    await expect(mode).toHaveValue('unattended');
    await expect(mode.locator('option')).toHaveCount(4);
    batch(requests[0].res,[tool('read','read',{path:outside}),'one']);
    await expect.poll(()=>requests.length,{timeout:15000}).toBe(2);
    const text=JSON.stringify(requests[1].messages);
    expect(text).toContain('OUTSIDE_FIXTURE_271');
    expect(text).toContain('owner chose unattended');
    expect(text).not.toContain('НЕОТПРАВЛЕННЫЙ_ТЕКСТ');
    expect(inspect(home).prompts).toBe(0);
    await mode.selectOption('ask');
    await expect(mode).toHaveValue('ask');
    batch(requests[1].res,['two']);
    await expect(page.locator('.answer')).toContainText('из-за режима задачи');
    await page.getByText('Нет (N)').click();
    await ready();
    await expect(mode).toHaveValue('ask');
    expect(inspect(home).prompts).toBe(1);
    expect(requests).toHaveLength(3);
  },{script:true});
});

for(const target of ['ask','unattended'])test('switch to '+target+' survives pausing before the next snapshot and remains selected after the task',async({page},info)=>{
  test.setTimeout(60000);
  const mode=page.getByLabel('Режим работы');
  const seen=[];
  await withLocalModel(page,info,(messages,res)=>{
    seen.push(JSON.stringify(messages));
    if(seen.length===1){
      res.writeHead(200,{'Content-Type':'text/event-stream'});
      res.write(': pause here\n\n');
      return;
    }
    batch(res,seen.length===2?['routine']:[]);
  },async({ready,home})=>{
    await mode.selectOption('ask');
    await expect(mode).toHaveValue('ask');
    if(target==='ask'){
      await mode.selectOption('unattended');
      await expect(mode).toHaveValue('unattended');
    }
    await start(page,'Проверь команду.');
    await expect.poll(()=>seen.length).toBe(1);
    await page.locator('.steering select').selectOption(target);
    await expect(mode).toHaveValue(target);
    await page.getByRole('button',{name:'Пауза',exact:true}).click();
    await ready();
    await start(page,'/resume');
    await page.getByLabel(/Номер задачи/).fill('1');
    await page.getByText('Ответить',{exact:true}).click();
    if(target==='ask')await page.getByText('Нет (N)').click();
    await expect(page.locator('.feed')).toContainText('Проверка завершена',{timeout:20000});
    await ready();
    if(target==='ask'){
      expect(inspect(home).prompts).toBe(1);
      expect(seen.at(-1)).toContain('Unattended execution has ended');
    }else{
      expect(inspect(home)).toMatchObject({prompts:0,actions:['allow']});
      expect(seen.at(-1)).toContain('owner chose unattended');
    }
    await expect(mode).toHaveValue(target);
  },{script:true});
});

test('switching back to Ask survives a crash while the model is still responding',async({page},info)=>{
  const mode=page.getByLabel('Режим работы');
  let pending;
  await withLocalModel(page,info,(_,res)=>{
    pending=res;
    res.writeHead(200,{'Content-Type':'text/event-stream'});
    res.write(': pause here\n\n');
  },async({crash})=>{
    await mode.selectOption('unattended');
    await expect(mode).toHaveValue('unattended');
    await start(page,'Проверь состояние.');
    await expect.poll(()=>!!pending).toBe(true);
    await page.locator('.steering select').selectOption('ask');
    await expect(mode).toHaveValue('ask');
    await crash();
  },{script:true});
  await withLocalModel(page,info,(_,res)=>batch(res,[]),async()=>{
    await expect(mode).toHaveValue('ask');
  },{script:true,trusted:null});
});

test('changing folder instructions prevents enabling unattended during a task',async({page},info)=>{
  const mode=page.getByLabel('Режим работы');
  let pending;
  await withLocalModel(page,info,(_,res)=>{pending=res},async({ready,cwd})=>{
    await mode.selectOption('ask');
    await expect(mode).toHaveValue('ask');
    await start(page,'Проверь состояние.');
    await expect.poll(()=>!!pending).toBe(true);
    writeFileSync(resolve(cwd,'AGENTS.md'),'Updated instructions');
    await page.locator('.steering select').selectOption('unattended');
    await expect(page.locator('.feed')).toContainText('Режим не изменён');
    await expect(mode).toHaveValue('ask');
    batch(pending,[]);
    await ready();
  },{script:true});
});

for(const remember of [false,true])test('Auto from a pending local approval covers the batch, then '+(remember?'survives a restart until trust changes':'stays in this conversation'),async({page},info)=>{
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
    const action=card.getByRole('button',{name:remember?'Авто для этой папки':'Авто в этом диалоге'});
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
    await expect(mode).toHaveValue('auto');
    const data=inspect(home);
    expect(data.prompts).toBe(1);
    expect(data.actions).toEqual(['approved','allow','allow']);
    expect(data.log[0]).toMatchObject({approved:true,mode:'auto',remember});
    expect(data.log).toHaveLength(remember?2:1);
  },{script:true});
  const once=()=>({index:0,id:'more',type:'function',function:{name:'bash',arguments:'{"cmd":"echo more"}'}});
  await withLocalModel(page,info,once,async({ready})=>{
    await expect(mode).toHaveValue('auto');
    await start(page,'Следующая задача');
    await expect(page.locator('.feed')).toContainText('Ответ принят');
    await ready();
    expect(await card.count()).toBe(0);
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
    await card.getByText('Авто в этом диалоге').click();
    await expect(card).toContainText('за пределами проекта',{timeout:15000});
    await card.getByText('Без подтверждений…').click();
    await expect(card.getByText('Не спрашивать в этом диалоге')).toBeVisible();
    await expect(card.getByText('Авто для этой папки')).toHaveCount(0);
    await card.getByText('Нет (N)').click();
    await expect(page.locator('.feed')).toContainText('Проверка завершена',{timeout:15000});
    await ready();
    expect(inspect(home).prompts).toBe(2);
    await expect(mode).toHaveValue('auto');
  },{script:true});
});

function tool(id,name,args) {
  return {id,type:'function',function:{name,arguments:JSON.stringify(args)}};
}

test('a command outside the project keeps the task across UI restart without replaying its answer',async({page},info)=>{
  test.setTimeout(60000);
  const file=info.outputPath('outside-chat.txt');
  writeFileSync(file,'EXTERNAL-CONTENT-478');
  const requests=[];
  let modelPort;
  const next=(messages,res)=>{
    requests.push(JSON.stringify(messages));
    if(requests.length===1){
      const cmd="cat '"+file.replaceAll('\\','/')+"'";
      batch(res,[tool('external','bash',{cmd})]);
    }else batch(res,[],requests.length===2?'EXTERNAL-ANSWER-478':'FOLLOWUP-OK');
  };
  await withLocalModel(page,info,next,async({ready,endpointUrl})=>{
    modelPort=Number(new URL(endpointUrl).port);
    await page.getByLabel('Режим работы').selectOption('unattended');
    await expect(page.getByLabel('Режим работы')).toHaveValue('unattended');
    await start(page,'Сохрани условие TASK-478');
    await expect(page.locator('.feed')).toContainText('EXTERNAL-ANSWER-478',{timeout:15000});
    await ready();
    expect(requests[1]).toContain('EXTERNAL-CONTENT-478');
  },{script:true});
  await withLocalModel(page,info,next,async({ready})=>{
    const feed=page.locator('.feed');
    await expect(feed).toContainText('Последний диалог проекта');
    await expect(feed).toContainText('TASK-478');
    await expect(feed).toContainText('В команде был путь вне проекта');
    await expect(feed).not.toContainText('EXTERNAL-ANSWER-478');
    for (const [lang,apply,notice] of [['en','Применить','The command used a path outside the project'],['ru','Apply','В команде был путь вне проекта']]) {
      await page.locator('zero-appearance button:visible').first().click();
      const dialog=page.locator('dialog.zero-appearance');
      await dialog.getByLabel('Language / Язык').selectOption(lang);
      await dialog.getByRole('button',{name:apply}).click();
      await expect(feed).toContainText(notice);
    }
    await ready();
    await start(page,'Продолжи');
    await expect(feed).toContainText('FOLLOWUP-OK');
    await ready();
    expect(requests[2]).toContain('TASK-478');
    expect(requests[2]).not.toMatch(/EXTERNAL-(ANSWER|CONTENT)-478/);
  },{script:true,trusted:true,modelPort});
});

for(const entry of ['grant','outside','auto','goal']){
  test('multiple tasks outside the project via '+entry,async({page},info)=>{
    test.setTimeout(80000);
    const file=info.outputPath('outside.csv');
    const other=info.outputPath('other.txt');
    writeFileSync(file,'name,total\nfixture,327\n');
    writeFileSync(other,'ANOTHER_FILE_271');
    const grant=tool('grant','request_grant',{path:file,mode:'ro',reason:'Analyze fixture'});
    const read=tool('read1','read',{path:file});
    const check=tool('read2','read',{path:other});
    const first=entry==='grant'?[grant,read]:[read,grant];
    const plan=status=>[tool(status,'plan_update',{items:[{step:'Verify',status}]})];
    const calls=[...(entry==='auto'?[['benign']]:entry==='goal'?[plan('in_progress')]:[]),first,['after_grant',check],
      ...(entry==='goal'?[plan('completed')]:[]),[],[]];
    const messages=[];
    const card=page.locator('.answer');
    const mode=page.getByLabel('Режим работы');
    await withLocalModel(page,info,(m,res)=>{
      messages.push(JSON.stringify(m));
      batch(res,calls.shift()??[]);
    },async({ready,home})=>{
      await mode.selectOption('ask');
      await expect(mode).toHaveValue('ask');
      if(entry==='goal'){
        await mode.selectOption('unattended');
        await expect(mode).toHaveValue('unattended');
      }
      await start(page,(entry==='goal'?'/goal ':'')+'Проверь оба файла и выполни команду.');
      if(entry==='auto'){
        await card.getByText('Без подтверждений…').click();
        await card.getByText('Авто в этом диалоге').click();
      }
      if(entry!=='goal'){
        await expect(card).toContainText('за пределами проекта',{timeout:20000});
        await page.reload();
        await card.getByText('Без подтверждений…').click();
        await card.getByText('Не спрашивать в этом диалоге').click();
      }
      await expect(page.locator('.feed')).toContainText('Проверка завершена',{timeout:20000});
      await ready();
      if(entry==='goal'){
        expect(messages.at(-1)).toContain('Check your proposed final answer');
        expect(messages[0]).toContain('owner chose unattended');
      }
      expect(messages.join(' ')).toContain('fixture,327');
      expect(messages.join(' ')).toContain('ANOTHER_FILE_271');
      const data=inspect(home);
      expect(data.prompts).toBe(entry==='auto'?2:entry==='goal'?0:1);
      if(entry!=='goal')expect(data.log.at(-1)).toMatchObject({approved:true,mode:'unattended',remember:false});
      await expect(mode).toHaveValue('unattended');
      calls.splice(0,calls.length,[tool('again','read',{path:other})],[]);
      await start(page,'Открой другой файл в новой задаче.');
      await expect.poll(()=>calls.length).toBe(0);
      await ready();
      expect(inspect(home).prompts).toBe(data.prompts);
      await mode.selectOption('ask');
      await expect(mode).toHaveValue('ask');
      calls.push([tool('after-reset','read',{path:other})],[]);
      await start(page,'Заново открой другой файл.');
      await expect(card).toContainText('за пределами проекта',{timeout:20000});
      await card.getByText('Нет (N)').click();
      await ready();
    },{script:true});
  });
}

test('unattended replan of a compound overwrite uses exact edits without opening approval',async({page},info)=>{
  test.skip(process.platform!=='win32','PowerShell classification');
  const seen=[];
  const cmd=`foreach($file in 'demo.txt','other.txt'){ $p=(Resolve-Path $file).Path; $txt=[IO.File]::ReadAllText($p); [IO.File]::WriteAllText($p,$txt.Replace('before','unexpected')) }; git diff --stat`;
  const calls=[
    [tool('replace','bash',{cmd})],
    [tool('read','read',{path:'demo.txt'})],
    [tool('edit','edit',{path:'demo.txt',old:'before',new:'after'})],
  ];
  await withLocalModel(page,info,(m,res)=>{
    seen.push(JSON.stringify(m));
    batch(res,calls.shift()??[]);
  },async({ready,home,cwd})=>{
    for (const f of ['demo.txt','other.txt'])writeFileSync(resolve(cwd,f),'before');
    await page.getByLabel('Режим работы').selectOption('unattended');
    await start(page,'Замени текст в файле demo.txt.');
    await expect(page.locator('.feed')).toContainText('Проверка завершена',{timeout:15000});
    await ready();
    expect(seen.join(' ')).toContain('Unverified shell overwrite');
    expect(inspect(home).prompts).toBe(0);
    expect(readFileSync(resolve(cwd,'demo.txt'),'utf8')).toBe('after');
    expect(readFileSync(resolve(cwd,'other.txt'),'utf8')).toBe('before');
  },{script:true});
});

test('unattended follow-up interrupts a timer and shows the answer before the plan finishes',async({page},info)=>{
  let turn=0,held;
  const plan=status=>[tool('plan'+turn,'plan_update',{items:[{step:'Проверить сборку',status}]})];
  await withLocalModel(page,info,(m,res)=>{
    turn++;
    if(turn===1)return batch(res,plan('in_progress'));
    if(turn===2)return batch(res,[tool('delay','bash',{cmd:'sleep 80'})]);
    if(turn===3)return batch(res,plan('in_progress'));
    if(turn===4)return batch(res,[],'Сборка ещё идёт, продолжаю проверку.');
    if(turn===5){held=res;return}
    batch(res,[]);
  },async({home,ready})=>{
    await page.getByLabel('Режим работы').selectOption('unattended');
    await start(page,'Проверь сборку.');
    await expect.poll(()=>inspect(home).actions.length).toBeGreaterThanOrEqual(2);
    await page.getByLabel('Задача',{exact:true}).fill('Что ты делаешь?');
    await page.getByRole('button',{name:'Уточнить сейчас',exact:true}).click();
    await expect.poll(()=>!!held,{timeout:10000}).toBe(true);
    const feed=page.locator('.feed');
    await expect(feed).toContainText('Сборка ещё идёт');
    batch(held,plan('completed'));
    await ready();
    await expect(feed).toContainText('Проверка завершена');
    expect(inspect(home).prompts).toBe(0);
    expect((await feed.innerText()).split('Сборка ещё идёт').length).toBe(2);
  },{script:true});
});

test('task access survives pause and opaque syntax triggers replanning without approval',async({page},info)=>{
  test.setTimeout(80000);
  const a=info.outputPath('part-a.txt'), b=info.outputPath('part-b.txt');
  writeFileSync(a,'INPUT_PART_A');
  writeFileSync(b,'INPUT_PART_B');
  const seen=[];
  await withLocalModel(page,info,(m,res)=>{
    seen.push(JSON.stringify(m));
    if(seen.length===1)return batch(res,[tool('a','read',{path:a})]);
    if(seen.length===2){
      res.writeHead(200,{'Content-Type':'text/event-stream'});
      res.write(': pause here\n\n');
      return;
    }
    if(seen.length===3)return batch(res,[tool('bad','bash',{cmd:"echo 'incomplete"})]);
    if(seen.length===4)return batch(res,[tool('b','read',{path:b}),'resolved']);
    batch(res,[]);
  },async({ready,home})=>{
    await start(page,'Сопоставь части отчёта.');
    await page.locator('.answer').getByText('Без подтверждений…').click();
    await page.locator('.answer').getByText('Не спрашивать в этом диалоге').click();
    await expect.poll(()=>seen.length).toBe(2);
    await page.getByRole('button',{name:'Пауза',exact:true}).click();
    await ready();
    await start(page,'/resume');
    await page.getByLabel(/Номер задачи/).fill('1');
    await page.getByText('Ответить',{exact:true}).click();
    await expect(page.locator('.feed')).toContainText('Проверка завершена',{timeout:20000});
    await ready();
    expect(seen.join(' ')).toContain('Shell syntax could not be verified');
    expect(seen.join(' ')).toContain('INPUT_PART_B');
    expect(inspect(home).prompts).toBe(1);
    await expect(page.getByLabel('Режим работы')).toHaveValue('unattended');
  },{script:true});
});
