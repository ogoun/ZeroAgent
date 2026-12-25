import {test,expect} from '@playwright/test';
import {spawnSync} from 'node:child_process';
import {readFileSync,writeFileSync} from 'node:fs';
import {withLocalModel} from './test-model.js';

for(const privacy of [false,true])test(privacy
  ? 'protected node completes rollback even when the next cloud request is blocked'
  : 'protected node in auto mode rejects raw writes and verifies rollback without another chat turn',async({page},info)=>{
  test.setTimeout(80000);
  const btn=name=>page.getByRole('button',{name,exact:true});
  const name='lab', state=info.outputPath('health');
  const win=process.platform==='win32';
  const p="'"+state.replaceAll("'",win?"''":"'\\''")+"'";
  const put=v=>win?"[IO.File]::WriteAllText("+p+",'"+v+"')":"printf %s '"+v+"' > "+p;
  const check=v=>win?"if ([IO.File]::ReadAllText("+p+") -ne '"+v+"') { exit 1 }":
    'test "$(cat '+p+')" = '+v;
  const plan={precheck:check('old'),verify:check('new'),rollback:put('old'),restored:check('old')};
  let requests=0,schema,description;
  const receipts=[];
  await withLocalModel(page,info,(messages,res,tools)=>{
    if(messages.at(-1).role==='tool'){
      receipts.push(messages.at(-1).content);
      res.writeHead(200,{'Content-Type':'text/event-stream'});
      for(const [delta,finish_reason] of [[{role:'assistant',content:'Ответ принят'},null],[{},'stop']])
        res.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
      res.end('data: [DONE]\n\n');
      return;
    }
    const task=tools.find(t=>t.function.name==='operator_task');
    schema=task?.function.parameters.properties;
    description=task?.function.description;
    const args={node:name,action:'command',command:put('maintenance')};
    if(++requests===2)args.maintenance=plan;
    const tool={index:0,id:'case'+requests,type:'function',function:{name:'operator_task',arguments:JSON.stringify(args)}};
    if(!privacy||requests!==2)return tool;
    // Force a real cloud pause outside the paired arguments and receipt.
    res.writeHead(200,{'Content-Type':'text/event-stream'});
    for(const delta of [{role:'assistant',content:'synthetic@example.invalid'},{tool_calls:[tool]},{}]){
      const finish_reason=Object.keys(delta).length?null:'tool_calls';
      res.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
    }
    res.end('data: [DONE]\n\n');
  },async({cwd,ready})=>{
    if(privacy){
      await btn('Подключить ZeroAgentMemory').click();
      await btn('Работать без памяти').click();
      await btn('Да (y)').click();
      await ready();
    }
    writeFileSync(state,'old');
    const worker=(args,input)=>spawnSync(process.env.BFG_TEST_BIN||'bfg',['operator',...args],{
      input,cwd,timeout:25000,windowsHide:true,env:{...process.env,ZA_HOME:info.outputPath('worker')}
    }).status;
    const opening=page.waitForRequest(r=>r.url().endsWith('/api/operators'));
    await btn('Оператор').click();
    let {id}=(await opening).postDataJSON();
    const api=op=>page.evaluate(async({id,op})=>(await fetch('/api/operators',{
      method:'POST',headers:{'X-ZeroAgent':sessionStorage.getItem('zeroagent')},body:JSON.stringify({id,op})
    })).json(),{id,op});
    const addr=(await page.getByText(/Приём включён/).textContent()).split(' · ')[1];
    const {invitation}=await api({action:'invite',name});
    expect(worker(['join','--agent',addr],invitation)).toBe(0);
    const tick=()=>worker(['run','--once']);
    expect(tick()).toBe(0);
    const {revision,nodes}=await api({action:'list'});
    expect(nodes[0].details.inventory.maintenance).toBe(true);
    await api({action:'manage',revision,edit:{kind:'override',names:[name],mode:'auto'}});
    await page.keyboard.press('Escape');
    await btn('Оператор').click();
    await btn('Защита обслуживания').click();
    await btn('Включить защиту').click();
    await expect(btn('Защита включена')).toBeVisible();
    await page.keyboard.press('Escape');
    for(let i=1;i<=2;i++){
      await page.getByLabel('Задача',{exact:true}).fill('Проверь обслуживание на узле lab, тест '+i);
      await btn('Отправить').click();
      if(privacy&&i===2){
        await expect.poll(async()=>{
          const paused=await page.locator('.feed').getByText(/Пауза \(privacy\)/).count();
          if(!paused&&requests===2)expect(tick()).toBe(0);
          return paused;
        },{timeout:25000,intervals:[300,650]}).toBeGreaterThan(0);
        await ready();
        expect(readFileSync(state,'utf8')).toBe('old');
        expect(requests).toBe(2);
        expect(receipts).toHaveLength(1);
        const reopening=page.waitForRequest(r=>r.url().endsWith('/api/operators'));
        await btn('Оператор').click();
        id=(await reopening).postDataJSON().id;
        const {history}=await api({action:'tasks',name,binding:nodes[0].binding});
        expect(history).toHaveLength(1);
        expect(history[0].report.exit.code).toBe(71);
        await page.keyboard.press('Escape');
        break;
      }
      await expect.poll(()=>{
        if(requests>=i && receipts.length<i)expect(tick()).toBe(0);
        return receipts.length;
      },{timeout:25000,intervals:[300,650]}).toBe(i);
      await ready();
      expect(readFileSync(state,'utf8')).toBe('old');
      await expect(btn('Нет (N)')).toHaveCount(0);
    }
    expect(schema.maintenance.required).toEqual(['precheck','verify','rollback','restored']);
    expect(description).toContain('maintenance is a worker capability');
    expect(description).toContain('maintenance_required only restricts allowed jobs');
    expect(schema.action.enum).not.toContain('security_updates_once');
    expect(receipts[0]).toContain('denied:');
    if(!privacy){
      expect(receipts[1]).toContain('rollback_verified');
      expect(receipts[1]).toContain('71');
    }
  },{script:true,operatorListen:'127.0.0.1:0',cloudFilter:privacy});
});
