import {test,expect} from '@playwright/test';
import {spawnSync} from 'node:child_process';
import {readFileSync,readdirSync} from 'node:fs';
import {DatabaseSync} from 'node:sqlite';
import {withLocalModel} from './test-model.js';

// This fixture trusts the project. Its file tools can accompany the node
// request, while local shell and permission grants must remain unavailable.
const trustedTools=['edit','glob','multi_edit','operator_task','project_file','read','search','zeroagent'];
function operatorTools(call){
  const tools=call.tools.map(t=>t.function);
  expect(tools.map(t=>t.name)).toEqual(trustedTools);
  return tools.find(t=>t.name==='operator_task').parameters.properties;
}

for(const restore of [false,true,'grow'])test(restore==='grow'?
  'an existing paused copy uses current authorized nodes for new wildcard commands and follow-ups':restore?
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
    if(restore && (n===4 || n===5 || (restore==='grow' && n===6))){
      res.writeHead(200,{'Content-Type':'text/event-stream'});
      res.write(': pending\n\n');
      const timer=setInterval(()=>res.write(': pending\n\n'),100);
      res.on('close',()=>clearInterval(timer));
      return;
    }
    if((restore==='grow' && n===9)||(!restore && (n===7||n===10)))return {index:0,id:'case'+n,type:'function',function:{
      name:'operator_task',arguments:JSON.stringify({node:'*',action:'inventory'})
    }};
    const read=win?"Get-Content -LiteralPath (Join-Path "+dir+" 'probe')":"cat "+dir+"/probe";
    const command=n===3?write:n===5?failed:restore==='grow'&&n===7?read:
      !restore&&(n===8||n===11)?write:null;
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
      7:'Каталог проверен ранее.',
      8:'Проверены доступные узлы.',
      9:'Только чтение.',
      12:'План составлен.',
      10:'Список проверен.'
    })[n]||'unexpected';
    res.writeHead(200,{'Content-Type':'text/event-stream'});
    for(const [delta,finish_reason] of [[{role:'assistant',content},null],[{},'stop']])
      res.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
    res.end('data: [DONE]\n\n');
  },async({cwd,home,ready})=>{
    const ask=async text=>{
      await page.getByLabel('Задача',{exact:true}).fill(text);
      await btn('Отправить').click();
    };
    const name='lab';
    const worker=(args,input,node=name)=>spawnSync(process.env.BFG_TEST_BIN||'bfg',['operator',...args],{
      input,cwd,timeout:20000,windowsHide:true,env:{...process.env,ZA_HOME:info.outputPath(node)}
    }).status;
    const tick=()=>worker(['run','--once']);
    const opening=page.waitForRequest(r=>r.url().endsWith('/api/operators'));
    await btn('Узлы').click();
    let {id}=(await opening).postDataJSON();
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
    const finish=async (count,extra)=>{
      await expect.poll(()=>{
        if(calls.length<count){
          expect(tick()).toBe(0);
          if(extra)expect(worker(['run','--once'],undefined,extra)).toBe(0);
        }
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
      if(restore==='grow'){
        await btn('Пауза').click();
        await ready();
        // Recreate a pre-upgrade paused copy. Only its frozen tool schema
        // supplied the aliases. Keep the original full grant digest intact.
        const projects=home+'/projects';
        const journal=new DatabaseSync(projects+'/'+readdirSync(projects)[0]+'/journal.db');
        let run,source;
        try {
          const copy=journal.prepare("SELECT lower(hex(id)) id,lower(hex(fork_of)) parent FROM runs WHERE status='paused' AND fork_of IS NOT NULL").get();
          run=copy.id;source=copy.parent;
          const {seq,state}=journal.prepare('SELECT seq,state FROM snapshots WHERE lower(hex(run_id))=? ORDER BY seq DESC LIMIT 1').get(run);
          const scope=JSON.parse(state).operator_scope;
          expect(scope).toMatch(/^group:[a-f0-9]{64}:[a-f0-9]{64}$/);
          journal.prepare('UPDATE snapshots SET state=? WHERE seq=? AND lower(hex(run_id))=?').run(state.replace(scope,scope.slice(0,70)),seq,run);
        } finally {journal.close();}
        const reopened=page.waitForRequest(r=>r.url().endsWith('/api/operators'));
        await btn('Узлы').click();
        id=(await reopened).postDataJSON().id;
        await expect(page.getByRole('dialog',{name:'Узлы',exact:true})).toBeVisible();
        const added='later';
        const {invitation}=await api({action:'invite',name:added});
        expect(worker(['join','--agent',addr],invitation,added)).toBe(0);
        expect(worker(['run','--once'],undefined,added)).toBe(0);
        const next=(await api({action:'list'})).nodes.find(x=>x.name===added);
        const assigned=await api({action:'assign',name:added,binding:next.binding,enabled:true});
        expect(assigned.nodes.filter(n=>n.enabled)).toHaveLength(2);
        expect(tick()).toBe(0);
        await page.keyboard.press('Escape');
        await ask('/resume');
        const row=page.locator('.choices details');
        await expect(row).toHaveCount(1);
        await expect(row.locator('summary')).toContainText('Копия …'+run.slice(-8)+' из …'+source.slice(-8));
        await row.locator('summary').click();
        await expect(row.locator('code')).toHaveCount(2);
        expect((await row.locator('code').allTextContents()).map(s=>s.replaceAll('-',''))).toEqual([run,source]);
        await row.getByRole('button',{name:/Продолжить/}).click();
        await expect(feed).toContainText('Доступно узлов 1 → 2');
        await expect(btn('Да (y)')).toBeVisible({timeout:10000});
        expect(operatorTools(calls[6]).node.description).toContain('later');
        expect(JSON.stringify(calls[6].messages)).toContain('Operator registry:');
        expect(JSON.stringify(calls[6].messages)).toContain('Current Operator contacts: 2/2');
        await expect(feed).toContainText('[lab, later]');
        await btn('Да (y)').click();
        await finish(8,added);
        expect(calls[7].messages.at(-1).content.match(/"code":0/g)).toHaveLength(2);
        expect(calls[7].messages.at(-1).content).toContain('"later"');
        await ask('А кто в списке?');
        await expect(feed).toContainText('Список проверен.');
        expect(operatorTools(calls[8]).node.description).toContain('later');
        expect(calls[9].messages.at(-1).content).toContain('"name":"lab"');
        expect(calls[9].messages.at(-1).content).toContain('"later"');
        expect(calls[9].messages.at(-1).content).toContain('"total":2');
        expect(calls[9].messages.at(-1).content.match(/"online":true/g)).toHaveLength(2);
        expect(readFileSync(path+'/probe','utf8')).toBe('ok');
        return;
      }
      await ready();
      operatorTools(calls[5]);
      expect(calls[5].messages.some(m=>m.role==='tool' && m.content.includes('"code":0'))).toBe(true);
      await ask('А какой был результат?');
      await expect(feed).toContainText('Каталог проверен ранее.');
      await ready();
      operatorTools(calls[6]);
      expect(JSON.stringify(calls[6].messages)).toContain('Current Operator contacts: 1/1');
      expect(JSON.stringify(calls[6].messages)).toContain('Результат сохранённой команды подтверждён.');
      expect(readFileSync(path+'/probe','utf8')).toBe('ok');
      return;
    }
    await finish(4);
    await expect(feed).toContainText('Запись проверена');
    operatorTools(calls[1]);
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
    for(const [mode,count] of [['read-only',9],['plan',12]]){
      await ask('/mode '+mode);
      await ready();
      await ask(goal);
      await finish(count);
      expect(calls[count-2].messages.at(-1).content).toContain('"name":"lab"');
      expect(calls[count-1].messages.at(-1).content).toContain('denied:');
      expect(tick()).toBe(0);
      expect(readFileSync(path+'/probe','utf8')).toBe('ok');
    }
  },{script:true,operatorListen:'127.0.0.1:0'});
});
