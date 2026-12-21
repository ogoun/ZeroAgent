import {test, expect} from '@playwright/test';
import {spawn,execFileSync} from 'node:child_process';
import {once} from 'node:events';
import {mkdirSync} from 'node:fs';
import {createInterface} from 'node:readline';
import {withLocalModel} from './test-model.js';

// NFR-05. Time from an unsolicited model delta on the wire to the browser's
// next paint opportunity. Both timestamps use the same monotonic Node clock.
// The interval also includes the browser -> test harness acknowledgement.
test('a live model event reaches a browser frame within 100 ms',async({page},info)=>{
  test.skip(!process.env.BFG_TEST_NFR,'Timing checks are opt-in on a quiet host');
  const times=[];
  let stream,start,calls=0;
  const marker=i=>'[chunk-'+i+']';
  const content=i=>marker(i)+' Проверяем видимый фрагмент ответа.\n';
  const send=(delta,finish_reason=null)=>stream.write('data: '+JSON.stringify({
    model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
  const count=30;
  await withLocalModel(page,info,(_,response)=>{
    calls++;
    stream=response;
    stream.writeHead(200,{'Content-Type':'text/event-stream'});
    start=performance.now();
    send({role:'assistant',content:content(0)});
  },async({ready})=>{
    await page.setViewportSize({width:390,height:844});
    await page.exposeFunction('markFrame',i=>{
      const end=performance.now();
      if(i!==times.length)throw Error('repeated or missing frame');
      times.push(end-start);
      if(times.length===count){
        send({},'stop');
        stream.end('data: [DONE]\n\n');
      }else{
        start=performance.now();
        send({content:content(times.length)});
      }
    });
    await page.evaluate(n=>{
      let i=0,pending=false;
      const observer=new MutationObserver(()=>{
        const el=document.querySelector('article.delta>div');
        if(pending||!el?.innerText.includes('[chunk-'+i+']'))return;
        pending=true;
        requestAnimationFrame(()=>requestAnimationFrame(()=>{
          if(!el.isConnected||!el.getClientRects().length)throw Error('hidden message');
          pending=false;
          if(i+1===n)observer.disconnect();
          window.markFrame(i++);
        }));
      });
      observer.observe(document.querySelector('.stream'),{childList:true,subtree:true,characterData:true});
    },count);
    await page.getByLabel('Задача',{exact:true}).fill('Покажи последовательность');
    await page.getByLabel('Отправить',{exact:true}).click();
    await expect.poll(()=>times.length,{timeout:10000}).toBe(count);
    await ready();
    expect(calls).toBe(1);
    expect(await page.locator('article.delta>div').textContent()).toBe(
      Array.from({length:count},(_,i)=>content(i)).join(''));
    await info.attach('frame-times',{body:JSON.stringify(times),contentType:'application/json'});
    const sorted=times.slice().sort((a,b)=>a-b);
    console.log('model event to browser frame, ms',JSON.stringify({
      n:count,first:times[0],p95:sorted[Math.ceil(.95*count)-1],max:sorted.at(-1)}));
    expect(sorted[0]).toBeGreaterThan(0);
    expect(sorted.at(-1)).toBeLessThanOrEqual(100);
  });
});

function workingSet(pid){
  if(process.platform==='win32'){
    return Number(execFileSync('powershell.exe',['-NoProfile','-NonInteractive','-Command',
      '(Get-Process -Id '+pid+').WorkingSet64'],{windowsHide:true,encoding:'utf8'}));
  }
  return 1024*Number(execFileSync('ps',['-o','rss=','-p',String(pid)],{encoding:'utf8'}));
}

test('loopback UI startup, browser acknowledgements and server working set',async({page},info)=>{
  test.skip(!process.env.BFG_TEST_NFR,'Timing checks are opt-in on a quiet host');
  test.setTimeout(90000);
  const samples={startMs:[],ackMs:[],rssBytes:[]};
  for(let n=0;n<10;n++){
    const cwd=info.outputPath('workspace'+n);
    mkdirSync(cwd,{recursive:true});
    const env={...process.env, ZA_HOME:info.outputPath('profile'+n),LLAMA_URL:'http://127.0.0.1:1'};
    delete env.ZA_MEMORY_TOKEN;
    delete env.ZAM_TOKEN;
    const start=performance.now();
    const server=spawn(process.env.BFG_TEST_BIN || 'bfg',['ui'],{cwd,env,windowsHide:true});
    const stopped=once(server,'exit');
    try{
      const lines=createInterface({input:server.stdout})[Symbol.asyncIterator]();
      const link=new URL((await lines.next()).value);
      const pin=(await lines.next()).value.match(/\d{8}/)[0];
      // The protected endpoint must be bound and enforce its authentication check.
      const res=await fetch(link.origin+'/api/events',{signal:AbortSignal.timeout(4000)});
      samples.startMs.push(performance.now()-start);
      expect(res.status).toBe(401);
      await res.text();
      await page.addInitScript(() => window === window.top && localStorage.setItem('zero.appearance.v1', JSON.stringify({language:'ru'})));
      await page.goto(link.href);
      await page.getByLabel('Одноразовый код').fill(pin);
      await page.getByText('Подключиться →').click();
      const ready=async()=>expect(page.locator('.badge')).toHaveText('Готов к работе');
      await ready();
      for(let i=0;i<5;i++){
        await page.getByLabel('Задача',{exact:true}).fill('/mode read-only');
        const elapsed=await page.evaluate(()=>new Promise((resolve,reject)=>{
          const count=()=>document.querySelectorAll('article.accepted').length;
          const before=count();
          const timer=setTimeout(()=>{observer.disconnect();reject(Error('missing acknowledgement'));},4000);
          const observer=new MutationObserver(()=>{
            if(count()<=before)return;
            const elapsed=performance.now()-t0;
            observer.disconnect();
            clearTimeout(timer);
            resolve(elapsed);
          });
          observer.observe(document.querySelector('.stream'),{childList:true,subtree:true});
          const t0=performance.now();
          document.querySelector('button.submit').click();
        }));
        samples.ackMs.push(elapsed);
        await ready();
      }
      samples.rssBytes.push(workingSet(server.pid));
      await page.getByLabel('Задача',{exact:true}).fill('/exit');
      await page.getByLabel('Отправить',{exact:true}).click();
      expect((await stopped)[0]).toBe(0);
    }finally{
      if(server.exitCode===null) server.kill();
    }
  }
  await info.attach('measurements',{body:JSON.stringify(samples),contentType:'application/json'});
  for(const [name,limit] of Object.entries({startMs:2000,ackMs:100,rssBytes:200000000})){
    const values=samples[name].sort((a,b)=>a-b);
    console.log(name,JSON.stringify({n:values.length,p95:values[Math.ceil(.95*values.length)-1],max:values.at(-1)}));
    expect(values[0]).toBeGreaterThan(0);
    expect.soft(values.at(-1)).toBeLessThanOrEqual(limit);
  }
});
