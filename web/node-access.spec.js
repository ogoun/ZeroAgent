import {test,expect} from '@playwright/test';
import {spawnSync} from 'node:child_process';
import {readFileSync} from 'node:fs';
import {withLocalModel} from './test-model.js';

for(const restore of [false,true])test(restore?
  'restoring a cancelled operator task keeps its receipt and destination for follow-ups':
  'a stale local file grant claim is corrected once in a node conversation',async({page},info)=>{
  test.setTimeout(80000);
  const calls=[],feed=page.locator('.feed');
  const btn=name=>page.getByRole('button',{name,exact:true});
  const path=info.outputPath('node-volume');
  const win=process.platform==='win32';
  const dir="'"+path.replaceAll("'",win?"''":"'\\''")+"'";
  const write=win
    ? "$ErrorActionPreference='Stop'; $p="+dir+"; [IO.Directory]::CreateDirectory($p) | Out-Null; [IO.File]::AppendAllText((Join-Path $p 'probe'),'ok'); Get-Content -LiteralPath (Join-Path $p 'probe')"
    : 'set -e; mkdir -m 700 '+dir+'; printf ok >> '+dir+'/probe; cat '+dir+'/probe';
  const failed=win?"Write-Output 'node-denial'; exit 13":"printf 'node-denial'; exit 13";
  const goal='Проверь, куда можно писать резервные копии на всех узлах проекта';
  const followup='Создай каталог архива и проверь запись в него';
  const stale='Инструмент самостоятельного запроса файловых разрешений недоступен.';
  await withLocalModel(page,info,(messages,res,tools)=>{
    const n=calls.push({messages,tools});
    if(restore && (n===4 || n===5)){
      res.writeHead(200,{'Content-Type':'text/event-stream'});
      res.write(': pending\n\n');
      const timer=setInterval(()=>res.write(': pending\n\n'),100);
      res.on('close',()=>clearInterval(timer));
      return;
    }
    const command=n===3?write:n===5?failed:null;
    if(command)return {index:0,id:'case'+n,type:'function',function:{
      name:'operator_task',arguments:JSON.stringify({node:'*',action:'command',command})
    }};
    const content=({
      1:'Место выбрано. Для создания архива понадобятся права.',
      2:stale,
      4:'Запись проверена',
      // Even if the model mentions the local grant tool after an actual
      // failure, the controller must never initiate another attempt.
      6:restore?'Результат сохранённой команды подтверждён.':'Код 13. request_grant недоступен и не поможет.',
      7:'Каталог проверен ранее.'
    })[n]||'unexpected';
    res.writeHead(200,{'Content-Type':'text/event-stream'});
    for(const [delta,finish_reason] of [[{role:'assistant',content},null],[{},'stop']])
      res.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
    res.end('data: [DONE]\n\n');
  },async({cwd,ready})=>{
    const ask=async text=>{
      await page.getByLabel('Задача',{exact:true}).fill(text);
      await btn('Отправить').click();
    };
    const name='lab';
    const worker=(args,input)=>spawnSync(process.env.BFG_TEST_BIN||'bfg',['operator',...args],{
      input,cwd,timeout:20000,windowsHide:true,env:{...process.env,ZA_HOME:info.outputPath(name)}
    }).status;
    const tick=()=>worker(['run','--once']);
    const opening=page.waitForRequest(r=>r.url().endsWith('/api/operators'));
    await btn('Оператор').click();
    const {id}=(await opening).postDataJSON();
    const api=op=>page.evaluate(async({id,op})=>(await fetch('/api/operators',{
      method:'POST',headers:{'X-ZeroAgent':sessionStorage.getItem('zeroagent')},body:JSON.stringify({id,op})
    })).json(),{id,op});
    const addr=(await page.getByText(/Приём включён/).textContent()).split(' · ')[1];
    const {invitation}=await api({action:'invite',name});
    expect(worker(['join','--agent',addr],invitation)).toBe(0);
    expect(tick()).toBe(0);
    const {binding}=(await api({action:'list'})).nodes[0];
    const {revision}=await api({action:'assign',name,binding,enabled:true});
    const config=await api({action:'manage',revision,edit:{kind:'override',names:[name],mode:'auto'}});
    expect(config.nodes[0].automatic).toBe(true);
    await page.keyboard.press('Escape');
    const finish=async count=>{
      await expect.poll(()=>{
        if(calls.length<count)expect(tick()).toBe(0);
        return calls.length;
      },{timeout:17000,intervals:[500,1200]}).toBe(count);
      await ready();
      await expect(btn('Нет (N)')).toHaveCount(0);
    };
    await ask(goal);
    await expect(feed).toContainText('Место выбрано');
    await ready();
    await ask(followup);
    if(restore){
      await expect.poll(()=>{
        if(calls.length<4)expect(tick()).toBe(0);
        return calls.length;
      },{timeout:17000,intervals:[500,1200]}).toBe(4);
      for(const [index,stop] of ['Пауза','Отменить'].entries()){
        await btn(stop).click();
        await ready();
        await ask('/resume');
        const row=page.locator('.choices details');
        await row.locator('summary').click();
        await row.getByRole('button',{name:index?/Продолжить в копии/:/Продолжить/}).click();
        await expect.poll(()=>calls.length).toBe(index+5);
      }
      await ready();
      expect(calls[5].tools.map(t=>t.function.name)).toEqual(['operator_task']);
      expect(calls[5].messages.some(m=>m.role==='tool' && m.content.includes('"code":0'))).toBe(true);
      await ask('А какой был результат?');
      await expect(feed).toContainText('Каталог проверен ранее.');
      await ready();
      expect(calls[6].tools.map(t=>t.function.name)).toEqual(['operator_task']);
      expect(JSON.stringify(calls[6].messages)).toContain('Результат сохранённой команды подтверждён.');
      expect(readFileSync(path+'/probe','utf8')).toBe('ok');
      return;
    }
    await finish(4);
    await expect(feed).toContainText('Запись проверена');
    expect(calls[1].tools.map(t=>t.function.name)).toEqual(['operator_task']);
    const history=JSON.stringify(calls[1].messages);
    expect(history).toContain(goal);
    expect(history).toContain(followup);
    expect(history).toContain('Operator account');
    expect(history).not.toContain('request_grant');
    expect(history).not.toContain('<grants>');
    expect(calls[2].messages.at(-1).content).toContain('Local filesystem grants do not control node paths');
    expect(calls[3].messages.at(-1).content).toContain('"code":0');
    expect(readFileSync(path+'/probe','utf8')).toBe('ok');
    await ask('Проверь доступ ещё раз');
    await finish(6);
    await expect(feed).toContainText('Код 13.');
    expect(calls[5].messages.at(-1).content).toContain('"code":13');
    expect(calls).toHaveLength(6);
  },{script:true,operatorListen:'127.0.0.1:0'});
});
