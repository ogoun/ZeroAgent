import assert from 'node:assert/strict';
import {execFileSync} from 'node:child_process';
import {createInterface} from 'node:readline';

export async function pair(daemon){
  const lines=createInterface({input:daemon.stdout})[Symbol.asyncIterator]();
  const url=new URL((await lines.next()).value);
  const pin=(await lines.next()).value.match(/\d{8}/)[0];
  const origin=url.origin;
  const auth=await fetch(origin+'/api/pair',{method:'POST',headers:{origin},
    body:url.hash.slice(1)+'.'+pin,signal:AbortSignal.timeout(4000)});
  assert.equal(auth.status,200);
  const headers={origin,'X-ZeroAgent':await auth.text(),cookie:auth.headers.get('set-cookie').split(';')[0]};
  return {origin,headers};
}

export function rss(pid){
  if(process.platform==='win32'){
    return Number(execFileSync('powershell.exe',['-NoProfile','-NonInteractive','-Command',
      '(Get-Process -Id '+pid+').WorkingSet64'],{windowsHide:true,encoding:'utf8'}));
  }
  return 1024*Number(execFileSync('ps',['-o','rss=','-p',String(pid)],{encoding:'utf8'}));
}

export async function stop(origin,headers){
  const events=await fetch(origin+'/api/events',{headers,signal:AbortSignal.timeout(6000)});
  const reader=events.body.pipeThrough(new TextDecoderStream()).getReader();
  let text='';
  try {
    while(text.length<65536){
      const {done,value}=await reader.read();
      if(done)break;
      text+=value;
      const lines=text.split('\n');
      text=lines.pop();
      for(const row of lines){
        if(!row.startsWith('data:'))continue;
        const entry=JSON.parse(row.slice(5));
        if(entry.kind==='ready'){
          const response=await fetch(origin+'/api/act',{method:'POST',headers,signal:AbortSignal.timeout(6000),
            body:JSON.stringify({id:entry.id,kind:'reply',text:'/exit'})});
          assert.equal(response.status,202);
          return;
        }
      }
    }
    throw Error('daemon dialog never became ready');
  } finally {await reader.cancel();}
}
