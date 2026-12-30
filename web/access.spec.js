import {test,expect} from '@playwright/test';
import {withLocalModel} from './test-model.js';

// SEC-080…089. Only the disposable loopback test process receives these requests.
// The test never copies the pairing URL, cookie or tab proof out of the browser.
const offline=(_,res)=>res.writeHead(500).end();
function isolated(response,main=false){
  const h=response.headers();
  const allowed=main?'(self)':'()';
  expect(h['permissions-policy']).toBe('camera=(), microphone='+allowed+', geolocation=(), on-device-speech-recognition='+allowed);
  for(const field of ['access-control-allow-origin','access-control-allow-credentials','access-control-allow-headers']){
    expect(h[field]).toBeUndefined();
  }
  expect(h['x-content-type-options']).toBe('nosniff');
  expect(h['referrer-policy']).toBe('no-referrer');
  expect(h['cache-control']).toBe('no-store');
  expect(h['cross-origin-resource-policy']).toBe('same-origin');
  expect(h['cross-origin-opener-policy']).toBe('same-origin');
  expect(h['x-frame-options']).toBe('DENY');
  const rules=h['content-security-policy'].split(';').map(s=>s.trim());
  for(const directive of ['default-src','object-src','base-uri','frame-ancestors','form-action']){
    expect(rules).toContain(directive+" 'none'");
  }
  expect(rules).toContain("img-src 'self' blob:");
  expect(rules).toContain("media-src blob:");
  for(const directive of ['script-src','style-src','connect-src']){
    expect(rules).toContain(directive+" 'self'");
  }
}

test('loopback API checks origin and response policy on each route',async({page,request},info)=>{
  await withLocalModel(page,info,offline,async({ready})=>{
    const location=new URL(page.url());
    expect(location.hostname).toBe('127.0.0.1');
    expect(location.hash.length).toBe(0);
    const base=location.origin;
    const foreign='https://example.invalid';
    for(const path of ['/','/app.js','/app.css','/appearance.js','/appearance.css','/start.js','/phone.css','/timeline.js','/timeline.css','/peers.js','/peers.css','/login.css','/attachment.js','/csv.js','/attachment.css','/dictation.js','/dictation.css','/licenses.txt','/markdown.js','/markdown.css','/artifact.js','/artifact.css','/highlight.css','/tree.css','/templates.js','/templates.css','/wiki.js','/wiki.css','/commands.js','/workspace.js','/workspace.css','/fileRecords.js','/fileEditor.js','/fileReplay.js','/memoryHistory.js','/memoryHistory.css','/finder.js','/agenda.js','/agenda.css','/skills.js','/skills.css']){
      const response=await request.get(base+path);
      expect(response.status()).toBe(200);
      isolated(response,path==='/');
    }
    const before=await page.locator('.accepted').count();
    for(const path of ['/api/act','/api/pair','/api/reopen','/api/tree','/api/timeline','/api/peers','/api/terminals','/api/events','/api/markdown','/api/templates','/api/workspace','/api/file-edit']){
      const url=base+path;
      const method=path==='/api/events'?'GET':'POST';
      for(const headers of [{Origin:foreign},{Origin:'null'},{Host:'example.invalid',Origin:base}]){
        const result=await request.fetch(url,{method,headers});
        expect(result.status()).toBe(403);
        isolated(result);
      }
      if(method==='POST'){
        const missing=await request.post(url);
        expect(missing.status()).toBe(403);
        isolated(missing);
      }
      const preflight=await request.fetch(url,{method:'OPTIONS',headers:{
        Origin:foreign,'Access-Control-Request-Method':method,'Access-Control-Request-Headers':'X-ZeroAgent'}});
      expect(preflight.status()).toBe(403);
      isolated(preflight);
    }
    await ready();
    await expect(page.locator('.accepted')).toHaveCount(before);
  });
});

test('terminal proof stays in the tab and a failed handshake consumes its ticket',async({page},info)=>{
  await withLocalModel(page,info,offline,async({ready})=>{
    await ready();
    const result=await page.evaluate(async()=>{
      const body=JSON.stringify({session:'session',peer:'alpha',project:'demo'});
      const response=await fetch('/api/terminals',{method:'POST',body,
        headers:{'X-ZeroAgent':sessionStorage.getItem('zeroagent')}});
      if(!response.ok)return response.status;
      const {id,secret}=await response.json();
      const trySocket=value=>new Promise(resolve=>{
        const ws=new WebSocket('ws://'+location.host+'/api/terminals/'+id);
        let opened=false,answered=false;
        const timeout=setTimeout(()=>ws.close(),3000);
        ws.onopen=()=>{opened=true;ws.send(value);};
        ws.onmessage=()=>{answered=true;ws.close();};
        ws.onclose=()=>{clearTimeout(timeout);resolve({opened,answered});};
      });
      return [await trySocket('invalid'),await trySocket(secret)];
    });
    expect(result).toEqual([{opened:true,answered:false},{opened:false,answered:false}]);
  });
});

test('active tab keeps its session and a fresh profile cannot reopen it',async({page,context,browser},info)=>{
  await withLocalModel(page,info,offline,async({ready})=>{
    const base=new URL(page.url()).origin;
    const guest=await browser.newContext({serviceWorkers:'block'});
    try{
      const sibling=await context.newPage();
      await sibling.goto(base);
      await expect(sibling.locator('.badge')).toHaveText('Готов к работе');
      await sibling.close();
      const otherTab=await context.newPage();
      // Cookie alone cannot join, even in a tab of the same browser.
      const handle=await page.evaluate(()=>localStorage.getItem('zeroagent.reopen'));
      await page.evaluate(()=>localStorage.removeItem('zeroagent.reopen'));
      const otherProfile=await guest.newPage();
      for(const other of [otherTab,otherProfile]){
        let outgoing=0,roomRequests=0;
        await other.route('**/*',route=>{
          if(new URL(route.request().url()).pathname==='/api/rooms')roomRequests++;
          if(new URL(route.request().url()).origin===base)return route.continue();
          outgoing++;
          return route.abort();
        });
        await other.goto(base+'/?server=https%3A%2F%2Fexample.invalid&peer=example.invalid');
        const fresh=other===otherProfile;
        await expect(other.getByRole('heading',{name:fresh?'Sign in to project':'Вход в проект'})).toBeVisible();
        await expect(other.getByRole('button',{name:'Вернуться в проект'})).toHaveCount(0);
        await expect(other.getByLabel(fresh?'One-time code':'Одноразовый код')).toHaveCount(0);
        await expect(other.locator('.feed')).toHaveCount(0);
        const result=await other.evaluate(async()=>{
          const status=[];
          for(const [path,method] of [['events','GET'],['tree','POST'],['act','POST']]){
            const response=await fetch('/api/'+path,{method,signal:AbortSignal.timeout(2000)});
            status.push(response.status);
            await response.body?.cancel();
          }
          return {status,noProof:sessionStorage.getItem('zeroagent')===null,privateCookie:document.cookie===''};
        });
        expect(result).toEqual({status:[401,401,401],noProof:true,privateCookie:true});
        expect(roomRequests).toBe(0);
        expect(outgoing).toBe(0);
        // Each profile has its own budget. Three failures above, three
        // remaining. Anonymous traffic cannot lock out a paired device.
        const remaining=await other.evaluate(async()=>{
          const statuses=[];
          for(let i=0;i<4;i++) statuses.push((await fetch('/api/tree',{method:'POST'})).status);
          return statuses;
        });
        expect(remaining).toEqual([401,401,401,429]);
        await other.close();
      }
      // The public error limit never disables the original paired tab.
      await page.evaluate(saved=>localStorage.setItem('zeroagent.reopen',saved),handle);
      expect(await page.evaluate(async()=> (await fetch('/api/tree',{method:'POST'})).status)).toBe(429);
      await page.reload();
      await ready();
      await page.getByLabel('Задача',{exact:true}).fill('/progress');
      await page.getByLabel('Отправить',{exact:true}).click();
      await expect(page.locator('.accepted').last()).toHaveText('/progress');
      await ready();
    } finally {await guest.close();}
  });
});
