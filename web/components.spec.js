import {test,expect} from '@playwright/test';
import {withLocalModel} from './test-model.js';

test('component inspection and HTTP schedules return receipts from the running UI',async({page},info)=>{
  test.setTimeout(50000);
  const responses=[],toolsSeen=[];
  const script=[
    ['zeroagent',{topic:'relay'}],
    ['schedule_task',{action:'watch_http',url:'https://status.invalid/health',every_seconds:600}],
    ['zeroagent',{topic:'schedules'}],
    ['schedule_task',{action:'pause',id:1}],
    ['schedule_task',{action:'resume',id:1}],
    ['schedule_task',{action:'cancel',id:1}],
    ['zeroagent',{topic:'overview'}],
  ];
  await withLocalModel(page,info,(messages,res,tools)=>{
    const result=messages.findLast(m=>m.role==='tool');
    if(result)responses.push(result.content);
    toolsSeen.push(tools.map(t=>t.function.name));
    if(responses.length<script.length){
      const [name,args]=script[responses.length];
      return {index:0,id:'case'+responses.length,type:'function',function:{name,arguments:JSON.stringify(args)}};
    }
    res.writeHead(200,{'Content-Type':'text/event-stream'});
    for(const [delta,finish_reason] of [[{role:'assistant',content:'Проверено'},null],[{},'stop']])
      res.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
    res.end('data: [DONE]\n\n');
  },async({ready})=>{
    const draft=page.getByLabel('Задача',{exact:true});
    await draft.fill('Проверь состояние Relay и создай проверку доступности https://status.invalid/health каждые 10 минут. Покажи, приостанови, возобнови и отмени проверку.');
    await draft.press('Enter');
    await expect.poll(async()=>{
      const yes=page.getByText('Да (y)',{exact:true});
      if(await yes.isVisible())await yes.click();
      return responses.length;
    },{timeout:25000}).toBe(script.length);
    await ready();
    expect(toolsSeen[0]).toEqual(expect.arrayContaining(['zeroagent','schedule_task']));
    const json=responses.map(r=>JSON.stringify(r));
    expect(json[0]).toContain('zeroagent-relay');
    expect(json[0]).not.toContain('127.0.0.1');
    expect(json[1]).toContain('600');
    expect(json[2]).toContain('watch_http');
    expect(json[2]).toContain('chat_jobs_only');
    expect(json[3]).toContain('paused');
    expect(json[4]).toContain('active');
    expect(json[5]).toContain('removed');
    expect(json[6]).toContain('ZeroAIMemory');
    expect(json[6]).toContain('search the web');
    expect(json[6]).toContain('trusted_project');
    for(const key of ['server_configured','trusted_link_file','resumed_run','/memory status'])
      expect(json[6]).toContain(key);
    expect(json[6]).not.toContain('You are in general chat');
  },{script:true});
});
