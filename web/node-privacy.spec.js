import {test,expect} from '@playwright/test';
import {spawn} from 'node:child_process';
import {once} from 'node:events';
import {withLocalModel} from './test-model.js';

test('cloud checks keep Operator receipts, withhold risky arguments and never retry a job',async({page},info)=>{
  test.setTimeout(65000);
  const service='example-worker@lab.service';
  const address='synthetic@example.invalid';
  const reply='checks-finished\n- **A:** `demo-backup@alpha.service`\n- **B:** `demo-backup@beta.service`\nNo changes.';
  const script=process.platform==='win32'?"Write-Output '"+address+"'; exit 7":"printf '"+address+"'; exit 7";
  const actions=[
    {action:'service_status',service,node:'lab'},
    {action:'command',command:script,node:'lab'},
    {action:'inventory',node:'lab'}
  ];
  const requests=[];
  const btn=name=>page.getByRole('button',{name,exact:true});
  await withLocalModel(page,info,(messages,res)=>{
    requests.push(messages);
    const send=(content,tool)=>{
      res.writeHead(200,{'Content-Type':'text/event-stream'});
      const parts=[{role:'assistant',content}];
      if(tool)parts.push({tool_calls:[tool]});
      parts.push({});
      for(const delta of parts){
        const finish_reason=Object.keys(delta).length?null:tool?'tool_calls':'stop';
        res.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
      }
      res.end('data: [DONE]\n\n');
    };
    const n=requests.length;
    if(n===3)return send(reply);
    if(n===4)return send('follow-up received');
    const args=actions[n===5?2:n-1];
    if(!args)return send('unexpected');
    const tool={index:0,id:'case'+n,type:'function',function:{name:'operator_task',arguments:JSON.stringify(args)}};
    // A real block outside the paired arguments/results must still explain
    // what happens to previously issued jobs. No data leaves this fixture.
    if(n===5)return send('0000 0000 0000 0000',tool);
    return tool;
  },async({cwd,ready})=>{
    // The model fixture shares this event loop. A synchronous worker can
    // prevent the model from answering /props during a slow startup.
    const command=async(args,input)=>{
      const child=spawn(process.env.BFG_TEST_BIN||'bfg',['operator',...args],{
        cwd,timeout:18000,windowsHide:true,stdio:['pipe','ignore','ignore'],
        env:{...process.env,ZA_HOME:info.outputPath('worker')}
      });
      const closed=once(child,'close');
      child.stdin.end(input);
      expect((await closed)[0]).toBe(0);
    };
    const tick=()=>command(['run','--once']);
    const open=async()=>{
      const opening=page.waitForRequest(r=>r.url().endsWith('/api/operators'));
      await btn('Оператор').click();
      const id=(await opening).postDataJSON().id;
      await expect(page.getByRole('dialog',{name:'Узлы',exact:true})).toBeVisible();
      return op=>page.evaluate(async({id,op})=>(await fetch('/api/operators',{
        method:'POST',headers:{'X-ZeroAgent':sessionStorage.getItem('zeroagent')},body:JSON.stringify({id,op})
      })).json(),{id,op});
    };
    // The test Vault supplies only the endpoint credential.
    await btn('Подключить ZeroAgentMemory').click();
    await btn('Работать без памяти').click();
    await btn('Да (y)').click();
    await ready();
    const api=await open();
    const addr=(await page.getByText(/Приём включён/).textContent()).split(' · ')[1];
    const {invitation}=await api({action:'invite',name:'lab'});
    await command(['join','--agent',addr],invitation);
    await tick();
    const lab=(await api({action:'list'})).nodes.find(n=>n.name==='lab');
    await page.keyboard.press('Escape');
    const ask=async text=>{
      await page.getByLabel('Задача',{exact:true}).fill(text);
      await btn('Отправить').click();
    };
    const until=async n=>expect.poll(async()=>{
      if(requests.length===n-1)await tick();
      return requests.length;
    },{timeout:15000,intervals:[500,850]}).toBe(n);
    await ask('Проверь службу и выполни тест на узле lab');
    await until(2);
    const result=n=>JSON.parse(requests[n].at(-1).content.split('\n').slice(1).join('\n'));
    expect(JSON.stringify(requests[1])).not.toContain(service);
    expect(result(1).privacy).toContain('withheld');
    expect(result(1).nodes[0].name).toBe('lab');
    await btn('Да (y)').click();
    await until(3);
    await expect(page.locator('.feed')).toContainText('checks-finished');
    await ready();
    expect(JSON.stringify(requests[2])).not.toContain(address);
    expect(result(2).nodes[0].result.command).toMatchObject({code:7,output_withheld:true});
    const tasks=await (await open())({action:'tasks',name:'lab',binding:lab.binding});
    expect(tasks.history).toHaveLength(2);
    expect(tasks.history[0].job.kind.service).toBe(service);
    expect(tasks.history[1].report.exit.code).toBe(7);
    await page.keyboard.press('Escape');
    // A previous answer comes back as plain text in a new run, without
    // the original paired calls. Only the outgoing copy should be changed.
    await ask('Продолжи проверку на узле lab');
    await expect(page.locator('.feed')).toContainText('follow-up received');
    await ready();
    await expect(page.locator('.feed')).toContainText('demo-backup@alpha.service');
    const previous=requests[3].find(m=>m.role==='assistant'&&m.content?.includes('checks-finished'));
    expect(previous.content).toContain('No changes.');
    expect(previous.content.match(/identifier withheld/g)).toHaveLength(2);
    expect(JSON.stringify(requests[3])).not.toContain('demo-backup@');
    expect(requests[3].at(-1).content).toContain('Продолжи проверку на узле lab');
    expect((await (await open())({action:'tasks',name:'lab',binding:lab.binding})).history).toHaveLength(2);
    await page.keyboard.press('Escape');
    await ask('Проверь инвентарь узла lab');
    await expect(page.locator('.feed')).toContainText('Пауза (privacy)');
    await expect(page.locator('.feed')).toContainText('Оператор → Задания');
    await expect(page.locator('.feed')).toContainText('номер документа или карты');
    expect(requests).toHaveLength(5);
  },{script:true,trusted:null,operatorListen:'127.0.0.1:0',cloudFilter:true});
});
