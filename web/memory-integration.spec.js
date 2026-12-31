// Optional: BFG_TEST_ZAM_SERVER and BFG_TEST_BIN must name local executables.
// No pre-existing project, server, credentials, model or external listener.
import {expect, test} from '@playwright/test';
import {spawn, spawnSync} from 'node:child_process';
import {randomBytes, randomUUID} from 'node:crypto';
import {once} from 'node:events';
import {mkdirSync, readFileSync, renameSync, writeFileSync} from 'node:fs';
import {createServer} from 'node:http';
import {isAbsolute, join} from 'node:path';
import {withLocalModel} from './test-model.js';

const exe = process.env.BFG_TEST_ZAM_SERVER;
test.skip(!exe, 'Requires a local ZeroAIMemory server executable');

async function listen(server) {
  server.listen(0, '127.0.0.1');
  await once(server, 'listening');
  return '127.0.0.1:' + server.address().port;
}

async function isolatedMemory(info, run, {secondAccount=false}={}) {
  if (!isAbsolute(exe) || !isAbsolute(process.env.BFG_TEST_BIN || ''))
    throw Error('Specify absolute test binary paths');
  const cwd = info.outputPath('memory');
  mkdirSync(cwd, {recursive:true});
  const env = Object.fromEntries(Object.entries(process.env)
    .filter(([k])=>!/^(?:ZA_|ZAM_|BFG_|CUDA|HTTP_PROXY|HTTPS_PROXY|ALL_PROXY)/i.test(k)));
  const options = {env, cwd, windowsHide:true};
  const password = randomBytes(30).toString('hex');
  const hash = spawnSync(exe, ['hash-password'], {...options,input:password+'\n',encoding:'utf8',timeout:15000});
  if (hash.status !== 0) throw Error('Unable to prepare disposable admin');
  const socket = createServer();
  const addr = await listen(socket);
  await new Promise(resolve=>socket.close(resolve));
  const url = 'http://' + addr;
  const conf = join(cwd,'config.toml');
  writeFileSync(conf, [
    'data_dir="./store"', '[server]', 'bind="'+addr+'"',
    '[admin]', 'password_hash="'+hash.stdout.trim()+'"',
    '[qdrant]', 'mode="edge"', '[ml]', 'device="cpu"', ''
  ].join('\n'), {flag:'wx',mode:0o600});
  const server = spawn(exe, ['serve','--config',conf], {...options,stdio:'ignore'});
  const end = once(server, 'exit');
  let auth = {};
  async function api(path, body, method = body?'POST':'GET', headers = {}) {
    const response = await fetch(url+'/api/v1/'+path, {
      method, body:body ? JSON.stringify(body) : undefined,
      headers:{'Content-Type':'application/json',...auth,...headers},
      redirect:'error', signal:AbortSignal.timeout(6000),
    });
    if (!response.ok) throw Error(method+' '+path.split('/')[0]+' '+response.status);
    return response;
  }
  try {
    await expect.poll(async()=> {
      if (server.exitCode !== null) throw Error('Test server exited during startup');
      return api('health').then(()=>true,()=>false);
    }, {timeout:20000}).toBe(true);
    const session = await api('auth/login', {login:'admin',password});
    const {csrf}=await session.json();
    auth = {Cookie:session.headers.get('set-cookie').split(';')[0], 'X-CSRF-Token':csrf};
    const token = (await (await api('auth/tokens', {name:'Loopback test',access:'rw'})).json()).plaintext;
    if (!token) throw Error('Missing fixture token');
    const other=secondAccount?await (await api('admin/users',{name:'SecondUser'})).json():undefined;
    const browserAuth=auth;
    const issue=async (name,scope)=> {
      const session=await fetch(url+'/api/v1/auth/tokens',{
        method:'POST',headers:{...browserAuth,'Content-Type':'application/json'},
        body:JSON.stringify({name,access:'rw',scope}),redirect:'error',signal:AbortSignal.timeout(6000),
      });
      if(!session.ok)throw Error('Could not issue test token: '+session.status);
      return (await session.json()).plaintext;
    };
    const cookie=auth.Cookie;
    const {user_id}=await (await api('auth/me')).json();
    auth = {Authorization:'Bearer '+token};
    const guid = randomUUID();
    const solution = await (await api('solutions', {agent_solution_id:guid,name:'Test'})).json();
    expect(solution.agent_solution_id).toBe(guid);
    await run({api,issue,cookie,user_id,other, path:'spaces/'+guid+'/entries', memory:{token, solution, address:url}});
  } finally {
    if (server.exitCode === null) server.kill();
    await end;
  }
}

// Forward real requests to the disposable server and inject only selected response failures.
async function withFaults(address, run, intercept) {
  const relay = createServer(async(req,res)=>{
    try {
      if (!req.url.startsWith('/api/v1/')) throw Error('unexpected path');
      const body = [];
      for await (const part of req) body.push(part);
      const target = new URL(address);
      const reply = await fetch(address+req.url, {
        method:req.method, headers:{...req.headers,host:target.host},
        body:body.length ? Buffer.concat(body) : undefined, redirect:'error',
        signal:AbortSignal.timeout(8000)
      });
      const data = Buffer.from(await reply.arrayBuffer());
      if (intercept(req,res,reply.status,data)) return;
      res.writeHead(reply.status, {'Content-Type':reply.headers.get('content-type')||'application/json'});
      res.end(data);
    } catch { res.writeHead(502); res.end(); }
  });
  const url = 'http://'+await listen(relay);
  try { await run(url); }
  finally { relay.close(); relay.closeAllConnections(); }
}

// Deliver every write. Lose just the first successful task PATCH response.
async function withLostReply(address, run) {
  let lost = false;
  const patches = [];
  await withFaults(address,run,(req,res,status)=>{
    if(req.method!=='PATCH'||!req.url.includes('/entries/'))return;
    patches.push(status);
    if(!lost&&status===200){
      lost=true;
      res.writeHead(503,{'Content-Type':'application/json'});
      res.end('{}');
      return true;
    }
  });
  expect(lost).toBe(true);
  expect(patches).toEqual([200,200]);
}

function complete(res) {
  res.writeHead(200,{'Content-Type':'text/event-stream'});
  for (const [delta,finish_reason] of [[{role:'assistant',content:'Checked both examples.'},null],[{},'stop']])
    res.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
  res.end('data: [DONE]\n\n');
}


test('real server: sustained outage queues a new entry and reconnect delivers it once',async({page},info)=>{
  test.setTimeout(50000);
  await isolatedMemory(info,async({api,memory,path})=>{
    let offline=false,health=0,calls=0,receipt;
    const title='Check the deferred entry';
    const notes=async()=> (await (await api(path+'?kind=task')).json()).items.filter(row=>row.title===title);
    await withFaults(memory.address,async address=>{
      await withLocalModel(page,info,(messages,res)=>{
        const n=++calls;
        if(n===1)return {index:0,id:'case1',type:'function',function:{name:'memory_log',arguments:JSON.stringify({kind:'task',title,body:'Inspect both examples.'})}};
        if(n===2)receipt=messages.at(-1)?.content;
        complete(res);
      },async({ready})=>{
        const task=page.getByLabel('Задача',{exact:true}),feed=page.locator('.feed');
        const send=async v=>{await task.fill(v);await task.press('Enter')};
        await send('/memory full');
        await page.getByRole('button',{name:'Да (y)',exact:true}).click();
        await ready();
        offline=true;
        await send('Запиши задачу проверки');
        await expect(feed).toContainText('Checked both examples.',{timeout:15000});
        await ready();
        expect(health).toBe(3);
        expect(receipt).toContain('queued');
        expect(await notes()).toHaveLength(0);
        offline=false;
        await send('/new');
        await ready();
        await send('Проверь второй пример');
        await expect.poll(notes,{timeout:15000}).toHaveLength(1);
        await expect.poll(()=>calls).toBe(3);
        await ready();
        expect(await notes()).toHaveLength(1);
      },{script:true,memory:{...memory,address}});
    },(req,res)=>{
      if(offline && req.url==='/api/v1/health'){health++;res.destroy();return true}
    });
  });
});

const sessionFailures = {expired:401,denied:403,limited:429,overload:503,outage:502};
for (const fault of ['cuts','lost response','gateway','replaced',...Object.keys(sessionFailures)]) test('real server: session handshake '+fault,async({page},info)=>{
  test.setTimeout(50000);
  await isolatedMemory(info,async({memory,issue})=>{
    const token=await issue('Project',{solutions:[memory.solution.agent_solution_id]});
    let active=false,posts=0,probes=0;
    const cuts=new Set(), models=[];
    await withFaults(memory.address,async address=>{
      await withLocalModel(page,info,(messages,res,tools)=>{
        models.push(tools.map(t=>t.function.name));
        complete(res);
      },async({ready})=>{
        const task=page.getByLabel('Задача',{exact:true}),feed=page.locator('.feed');
        const send=async v=>{await task.fill(v);await task.press('Enter')};
        await send('/memory full');
        await page.getByRole('button',{name:'Да (y)',exact:true}).click();
        await ready();
        active=true;
        await send('Назови первый день недели');
        if(['cuts','lost response','gateway'].includes(fault)){
          await expect(feed).toContainText('Checked both examples.',{timeout:17000});
          await ready();
          expect([...cuts].sort()).toEqual(fault==='cuts'?['create','health','lookup','project','verify']:['create']);
          expect(models).toHaveLength(1);
          expect(models[0]).toEqual(expect.arrayContaining(['memory_read','memory_log']));
        }else{
          const expected = fault==='replaced'?'Сессия не соответствует запуску':'Поиск сессии · HTTP '+sessionFailures[fault];
          await expect(feed).toContainText(expected);
          await ready();
          expect(models).toHaveLength(0);
          expect(probes).toBe({replaced:2,outage:3}[fault]??1);
        }
        expect(posts).toBe(sessionFailures[fault]?0:1);
        await expect(feed).not.toContainText('PRIVATE-FIXTURE');
      },{memory:{...memory,address,token}});
    },(req,res,status,data)=>{
      if(!active)return;
      const path=req.url, read=req.method==='GET'&&/^\/api\/v1\/sessions\/za-[\w-]+$/.test(path);
      if(read)probes++;
      const write=req.method==='POST'&&path==='/api/v1/sessions';
      if(write)posts++;
      if(sessionFailures[fault]&&read){
        if(fault==='overload')res.setHeader('Retry-After','60');
        res.writeHead(sessionFailures[fault],{'Content-Type':'application/problem+json'});
        res.end(JSON.stringify({title:'PRIVATE-FIXTURE'}));
        return true;
      }
      if(fault==='replaced'&&read&&status===200){
        res.writeHead(200,{'Content-Type':'application/json'});
        res.end(JSON.stringify({...JSON.parse(data),solution:randomUUID()}));
        return true;
      }
      const project=req.method==='GET'&&path==='/api/v1/solutions/'+memory.solution.agent_solution_id;
      const phase=path==='/api/v1/health'?'health':project?'project':write&&status===201?'create':read?(posts?'verify':'lookup'):null;
      if(fault==='gateway'&&phase==='create'){
        cuts.add(phase);
        res.writeHead(502);
        res.end();
        return true;
      }
      if((fault==='cuts'||(fault==='lost response'&&phase==='create'))&&phase&&!cuts.has(phase)){
        cuts.add(phase);
        // Truncate one successful GET body and lose the complete POST response.
        if(phase==='verify'){
          res.writeHead(200,{'Content-Type':'application/json','Content-Length':data.length});
          res.write(data.subarray(0,5),()=>res.destroy());
        }else res.destroy();
        return true;
      }
    });
  });
});

test('real server: same owner, rw/all before registration and a project token after registration',async({page},info)=>{
  test.setTimeout(80000);
  await isolatedMemory(info,async({api,memory,issue,user_id})=>{
    const id=memory.solution.agent_solution_id;
    const limited=await issue('This project',{solutions:[id]});
    const excluded=await issue('Knowledge only',{knowledge:true});
    const seen=[];
    const model=(messages,res,tools)=>{
      seen.push(tools.map(t=>t.function.name));
      complete(res);
    };
    const task=page.getByLabel('Задача',{exact:true});
    const send=async v=>{await task.fill(v);await task.press('Enter')};
    const settings=page.getByRole('dialog',{name:'Подключение ZeroAIMemory'});
    const status=settings.getByRole('status');
    const feed=page.locator('.feed');
    const yes=page.locator('form.answer').getByRole('button',{name:'Да (y)',exact:true});
    const connect=async(ready,token)=>{
      await send('/memory setup');
      if(token)await settings.getByLabel('Токен агента').fill(token);
      await settings.getByLabel('Доступ к памяти проекта').selectOption('full');
      if(process.platform==='win32')await settings.getByLabel('Запомнить в Windows').check();
      await settings.getByRole('button',{name:'Проверить',exact:true}).click();
      await expect(status).toContainText('Текущий проект есть в списке токена');
      await settings.getByRole('button',{name:'Подключить',exact:true}).click();
      await expect(settings).toHaveCount(0);
      await expect(yes.or(page.locator('.badge').filter({hasText:'Готов к работе'})).first()).toBeVisible();
      if(await yes.isVisible())await yes.click();
      await ready();
    };
    const verify=async(ready)=>{
      const reports=feed.locator('article.note').filter({hasText:'Режим памяти · полный'});
      const before=await reports.count();
      await send('/memory status');
      // The preceding report and idle badge can still be on screen until
      // the new command is acknowledged on the event stream.
      await expect(reports).toHaveCount(before+1);
      await expect(reports.last()).toContainText('owner');
      await expect(feed).not.toContainText('HTTP 404');
      await ready();
      const n=seen.length;
      await send('Тест чтения и записи '+(n+1));
      await expect.poll(()=>seen.length,{timeout:12000}).toBe(n+1);
      await ready();
      expect(seen[n]).toEqual(expect.arrayContaining(['memory_read','memory_log']));
    };
    for(const token of [memory.token,limited]){
      const headers={Authorization:'Bearer '+token};
      const spaces=await (await api('spaces',undefined,'GET',headers)).json();
      expect(spaces.user.id).toBe(user_id);
      expect(spaces.spaces.some(s=>s.agent_solution_id===id)).toBe(true);
      const detail=await (await api('solutions/'+id,undefined,'GET',headers)).json();
      expect(detail).toMatchObject({role:'owner',effective_access:'rw',agent_solution_id:id});
    }
    let modelPort;
    await withLocalModel(page,info,model,async({ready,cwd,endpointUrl})=>{
      modelPort=Number(new URL(endpointUrl).port);
      await connect(ready);
      await verify(ready);
      await send('/memory setup');
      await settings.getByLabel('Токен агента').fill(excluded);
      await settings.getByRole('button',{name:'Подключить',exact:true}).click();
      await expect(status).toContainText('Текущего проекта нет в списке токена');
      await expect(status).toContainText('Подключение не изменилось');
      await page.keyboard.press('Escape');
      await ready();
      await verify(ready);
      await connect(ready,limited);
      await verify(ready);
      expect(readFileSync(join(cwd,'.zeroaimemory','solution.toml'),'utf8')).toContain(id);
    },{memory});
    // Restart without the environment token using the saved Windows profile.
    if(process.platform==='win32'){
      await withLocalModel(page,info,model,async({ready})=>verify(ready),{trusted:true,modelPort});
    }
    expect((await (await api('solutions')).json()).map(row=>row.agent_solution_id)).toEqual([id]);
  });
});

test('real server: Connect keeps a working profile when the candidate cannot see this project',async({page},info)=>{
  test.setTimeout(50000);
  await isolatedMemory(info,async({api,memory,other})=>{
    const token=other.token.plaintext;
    const id=memory.solution.agent_solution_id;
    await withLocalModel(page,info,()=>{throw Error('unexpected model request')},async({ready,cwd})=>{
      const task=page.getByLabel('Задача',{exact:true});
      const send=async v=>{await task.fill(v);await task.press('Enter')};
      const feed=page.locator('.feed');
      const binding=join(cwd,'.zeroaimemory','solution.toml');
      const before=readFileSync(binding,'utf8');
      await send('/memory setup');
      const settings=page.getByRole('dialog',{name:'Подключение ZeroAIMemory'});
      await settings.getByLabel('Токен агента').fill(token);
      await settings.getByLabel('Доступ к памяти проекта').selectOption('full');
      if(process.platform==='win32')await settings.getByLabel('Запомнить в Windows').check();
      await settings.getByRole('button',{name:'Подключить',exact:true}).click();
      const status=settings.getByRole('status');
      await expect(status).toContainText('Аккаунт · SecondUser');
      await expect(status).toContainText('Текущего проекта нет в списке токена');
      await expect(status).toContainText('Подключение не изменилось');
      await expect(status).toHaveClass('warn');
      await expect(settings.getByLabel('Токен агента')).toBeEnabled();
      await expect(feed).not.toContainText('SecondUser');
      await expect(feed).not.toContainText('Подключение ZeroAIMemory проверено');
      await page.keyboard.press('Escape');
      await ready();
      await send('/memory status');
      await expect(feed).toContainText('owner');
      await expect(feed).not.toContainText('HTTP 404');
      await ready();
      expect(readFileSync(binding,'utf8')).toBe(before);
      const list=await (await api('solutions',undefined,'GET',{Authorization:'Bearer '+token})).json();
      expect(list).toHaveLength(0);
      expect((await (await api('solutions')).json()).map(row=>row.agent_solution_id)).toEqual([id]);
    },{memory});
  },{secondAccount:true});
});

test('real server: an accepted token for a second account can retry after access is granted',async({page},info)=>{
  test.setTimeout(50000);
  await isolatedMemory(info,async({api,memory,other})=>{
    const token=other.token.plaintext;
    const id=memory.solution.agent_solution_id;
    const seen=[];
    await withLocalModel(page,info,(messages,res,tools)=>{
      seen.push({task:JSON.stringify(messages).includes('Проверка после выдачи доступа'),tools:tools.map(t=>t.function.name)});
      complete(res);
    },async({ready})=>{
      const task=page.getByLabel('Задача',{exact:true}),question=page.locator('form.answer');
      const send=async v=>{await task.fill(v);await task.press('Enter')};
      const choose=name=>question.getByRole('button',{name,exact:true}).click();
      await send('/memory status');
      const feed=page.locator('.feed');
      await expect(feed).toContainText('токен accepted');
      await expect(feed).toContainText('HTTP 404. Проекта нет в списке этого токена');
      await ready();
      await send('/memory setup');
      const settings=page.getByRole('dialog',{name:'Подключение ZeroAIMemory'});
      await settings.getByRole('button',{name:'Проверить',exact:true}).click();
      const status=settings.getByRole('status');
      await expect(status).toContainText('Аккаунт · SecondUser');
      await expect(status).toContainText('Текущего проекта нет в списке токена');
      await page.keyboard.press('Escape');
      await ready();
      await send('Проверка после выдачи доступа');
      await choose('Полный доступ');
      await choose('Да (y)');
      await expect(question).toContainText('HTTP 404');
      expect(seen).toHaveLength(0);
      // Request membership as the other user, then approve it as the owner.
      const request=await api('solutions',{agent_solution_id:id,name:'Test'},'POST',{Authorization:'Bearer '+token});
      expect(request.status).toBe(202);
      await choose('Повторить проверку');
      await expect(question).toContainText('HTTP 403');
      expect(seen).toHaveLength(0);
      await api('solutions/'+id+'/access/'+other.user.id+'/approve',{access:'rw'});
      await choose('Повторить проверку');
      await expect(feed).toContainText('Checked both examples.');
      await ready();
      expect(seen).toHaveLength(1);
      expect(seen[0].task).toBe(true);
      expect(seen[0].tools).toEqual(expect.arrayContaining(['memory_read','memory_log']));
      expect((await (await api('solutions')).json()).map(row=>row.agent_solution_id)).toEqual([id]);
    },{memory:{...memory,token}});
  },{secondAccount:true});
});

test('real server: new linked project on fresh profile uses the created solution',async({page},info)=>{
  test.setTimeout(80000);
  await isolatedMemory(info,async({api,memory})=>{
    const seen=[],results=[];
    await withLocalModel(page,info,(messages,res,tools)=>{
      const result=messages.findLast(m=>m.role==='tool');
      if(!result){
        seen.push(tools.map(t=>t.function.name));
        return {index:0,id:'case1',type:'function',function:{name:'zeroagent',arguments:JSON.stringify({topic:'memory'})}};
      }
      results.push(result.content);
      res.writeHead(200,{'Content-Type':'text/event-stream'});
      for(const [delta,finish_reason] of [[{role:'assistant',content:'Проверено'},null],[{},'stop']])
        res.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
      res.end('data: [DONE]\n\n');
    },async({ready})=>{
      const parent=info.outputPath('my projects');
      mkdirSync(parent,{recursive:true});
      const btn=name=>page.getByRole('button',{name,exact:true});
      const d=page.getByRole('dialog',{name:'Новый проект'});
      const task=page.getByLabel('Задача',{exact:true});
      const send=async v=>{await task.fill(v);await btn('Отправить').click()};
      await btn('Новый проект').click();
      await d.getByLabel('Название проекта').fill('TestProject');
      await d.getByLabel('Каталог для новых проектов').fill(parent);
      await d.getByLabel('Подключить ZeroAIMemory').check();
      await btn('Создать проект').click();
      await btn('Да (y)').click();
      await expect(page.locator('.feed')).toContainText('ZeroAIMemory');
      const yes=btn('Да (y)');
      await expect(yes.or(page.locator('.badge').filter({hasText:'Готов к работе'})).first()).toBeVisible();
      if(await yes.isVisible())await yes.click();
      await ready();
      const sol=(await (await api('solutions')).json()).find(s=>s.name==='TestProject');
      expect(sol).toBeTruthy();
      const id=sol.agent_solution_id;
      const local=readFileSync(join(parent,'TestProject','.zeroaimemory','solution.toml'),'utf8');
      expect(local).toContain(id);
      await send('/memory status');
      await expect(page.locator('.feed')).toContainText('токен accepted');
      await expect(page.locator('.feed')).toContainText('owner');
      await ready();
      await send('Проверь доступ к памяти текущего проекта');
      await expect.poll(async()=>{
        if(await yes.isVisible())await yes.click();
        return results.length;
      },{timeout:15000}).toBeGreaterThan(0);
      await ready();
      expect(seen[0]).toEqual(expect.arrayContaining(['memory_read','memory_search','memory_log']));
      expect(results[0]).toContain('Full');
      expect(results[0]).toContain('write_access');
      await send('/exit');
      await expect(page.locator('.path strong')).toHaveText('workspace');
      await ready();
    },{script:true,memory});
  });
});

test('real server: pinned charts survive changes, a new turn and a report in memory',async({page},info)=>{
  test.setTimeout(90000);
  await isolatedMemory(info,async({api,path,memory,cookie})=>{
    const ids=[],calls=[];
    let next;
    await withLocalModel(page,info,(messages,res,tools)=>{
      const names=tools.map(t=>t.function.name);
      const last=messages.findLast(m=>m.role==='tool')||messages.at(-1);
      if(next){
        const {name,args}=next;
        next=null;
        if(!names.includes(name))throw Error('Missing '+name+' from '+names.join(','));
        return {index:0,id:'case'+calls.length,type:'function',function:{name,arguments:JSON.stringify(args)}};
      }
      calls.push(last.content);
      complete(res);
    },async({ready,cwd})=>{
      const input=page.getByLabel('Задача',{exact:true});
      const send=async text=>{await input.fill(text);await input.press('Enter')};
      const yes=page.getByRole('button',{name:'Да (y)',exact:true});
      const turn=async(text,name,args)=>{
        const n=calls.length;
        next={name,args};
        await send(text);
        await expect.poll(async()=>{
          if(await yes.isVisible())await yes.click();
          return calls.length;
        },{timeout:14000}).toBeGreaterThan(n);
        await ready();
        return calls[n];
      };
      await send('/memory full');await yes.click();await ready();
      const sample=process.env.BFG_TEST_PLOTS;
      const widths=sample?[901,902]:[301,302];
      for(const [index,width] of widths.entries()){
        const bytes=sample?readFileSync(join(sample,'tsne-'+width+'.png')).toString('base64'):await page.evaluate(w=>{
          const c=document.createElement('canvas');c.width=w;c.height=100;
          const g=c.getContext('2d');g.fillStyle=w===301?'green':'blue';
          g.fillRect(10,10,w-20,80);return c.toDataURL('image/png').split(',')[1];
        },width);
        writeFileSync(join(cwd,'plot.png'),Buffer.from(bytes,'base64'));
        const receipt=await turn('Show plot '+width,'show_artifact',{path:'plot.png',title:'Projection '+width});
        expect(receipt).toContain('artifact');
        expect(receipt).not.toContain(bytes.slice(0,20));
        const card=page.locator('article.artifact').last();
        await expect(card).toContainText('Projection '+width+' · v'+(index+1));
        await expect.poll(()=>card.locator('img').evaluate(i=>i.naturalWidth)).toBe(width);
        ids.push(await card.locator('details code').textContent());
      }
      renameSync(join(cwd,'plot.png'),join(cwd,'moved.png'));
      expect(await turn('List both results','list_artifacts',{})).toContain(ids[0]);
      const receipt=await turn('Save both projections in a memory report','publish_artifacts',
        {title:'Both projections',body:sample?'Iris · t-SNE 2D · 150 observations · perplexity 15 and 30.':'First green, then blue.',artifacts:ids});
      expect(receipt).toContain('saved');
      const report=page.getByRole('link',{name:'Открыть отчёт в ZeroAIMemory'}).last();
      await expect(report).toBeVisible();
      const url=await report.getAttribute('href');
      expect(url.startsWith(memory.address+'/#/')).toBe(true);
      const client=await page.context().newPage();
      try{
        const split=cookie.indexOf('=');
        await client.context().addCookies([{url:memory.address,name:cookie.slice(0,split),value:cookie.slice(split+1)}]);
        await client.goto(url);
        await expect(client.locator('body')).toContainText(sample?'150 observations':'First green, then blue.');
        await expect.poll(()=>client.locator('img').evaluateAll((nodes,values)=>nodes.map(n=>n.naturalWidth).filter(n=>values.includes(n)),widths)).toEqual(widths);
      }finally{await client.close()}
      await send('/results');
      const catalog=page.locator('.za-catalog');
      await expect(catalog.locator('.za-row')).toHaveCount(2);
      await catalog.locator('input').last().check();
      await catalog.getByText('В отчёт').click();
      const draft=page.locator('.za-report');
      await draft.locator('textarea').fill('Single chart');
      await draft.locator('[type=checkbox]').check();
      await draft.getByRole('button',{name:'Сохранить отчёт',exact:true}).click();
      await expect(draft.locator('a')).toBeVisible();
      await page.keyboard.press('Escape');await page.keyboard.press('Escape');
      expect(await turn('Restore the original projection','restore_artifact',{path:'copy.png',id:ids[0]})).toContain('created');
      expect(readFileSync(join(cwd,'copy.png')).readUInt32BE(16)).toBe(widths[0]);
    },{script:true,memory});
  });
});

test('real server: surface a live question only on the matching task in memory',async({page},info)=>{
  test.setTimeout(90000);
  await isolatedMemory(info,async({api,path,memory,cookie,user_id})=>{
    let n=0;
    await withLocalModel(page,info,(_,res)=>{
      const call=(name,args)=>({index:0,id:'case'+n,type:'function',function:{name,arguments:JSON.stringify(args)}});
      n++;
      if(n===1)return call('plan_update',{items:[{step:'Verify',status:'in_progress'}]});
      if(n===2)return call('ask_user',{question:'Какой столбец включить?',options:['A','B']});
      if(n===3)return call('plan_update',{items:[{step:'Verify',status:'completed'}]});
      complete(res);
    },async({ready})=>{
      const input=page.getByLabel('Задача',{exact:true});
      const send=async text=>{await input.fill(text);await input.press('Enter')};
      await send('/memory full');
      await page.getByRole('button',{name:'Да (y)',exact:true}).click();
      await ready();
      await send('Verify Juno archive');
      await expect(page.locator('.answer')).toBeVisible();
      const [row]=(await (await api(path+'?kind=task')).json()).items;
      expect(row.status).toBe('in_progress');
      const client=await page.context().browser().newPage();
      try{
        const split=cookie.indexOf('=');
        await client.context().addCookies([{url:memory.address,name:cookie.slice(0,split),value:cookie.slice(split+1)}]);
        await client.goto(memory.address+'/#/u/'+user_id+'/s/'+memory.solution.agent_solution_id+'/j/tasks');
        const badge=client.locator('a[href*="/sessions/"]', {hasText:/Нужен ответ|Needs a reply|Answer needed|Reply needed/}).first();
        await expect(badge).toBeVisible({timeout:12000});
        await expect(badge).toHaveAttribute('href','#/sessions/'+row.data.claimed_by.session);
        await page.locator('.answer').getByRole('button',{name:'A',exact:true}).click();
        await ready();
        await expect(badge).toHaveCount(0,{timeout:16000});
        const receipt=page.locator('article.brief details').last();
        await expect(receipt).toContainText('Снимок сеанса принят');
        await expect(receipt).toContainText('Задача записана или обновлена');
        const tree=client.locator('nav.tree');
        const journal=tree.getByRole('button',{name:/^(В работе|Work in progress) · Test/});
        if(!await journal.isVisible()){
          const project=tree.getByRole('button',{name:/^Test/}).first();
          if(!await project.isVisible())await tree.getByRole('button',{name:/^Solutions/}).first().click();
          await project.click();
        }
        await journal.click();
        const work=client.locator('dialog.journal');
        await work.locator('summary').first().click();
        await expect(work.locator('.doc.answer p').first()).toContainText('Checked both examples.');
        await work.locator('details.transcript summary').first().click();
        await expect(work.locator('details.transcript .turn').first()).toContainText('Juno');
        await client.keyboard.press('Escape');
        await client.goto(memory.address+'/#/source/k%3A'+row.id);
        await expect(client).toHaveURL(new RegExp('/j/tasks/'+row.id+'$'));
      }finally{await client.close()}
    },{script:true,memory});
  });
});

test('real server: history before clarification finds a later verification without a model search',async({page},info)=>{
  test.setTimeout(90000);
  await isolatedMemory(info, async({api,path,memory})=>{
    const record = async title=>(await api(path,{kind:'changelog',title,data:{kind:'fix'}})).json();
    await record('Juno archive verification pending');
    const verified=await record('Second task, Juno archive checksum verified');
    const seen=[];
    await withLocalModel(page,info,(messages,res)=>{
      if(seen.push(messages)>1)return complete(res);
      res.writeHead(200,{'Content-Type':'text/event-stream'});
      const content='Was the Juno archive verified?';
      for (const [delta,finish_reason] of [[{role:'assistant',content},null],[{},'stop']])
        res.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
      res.end('data: [DONE]\n\n');
    },async({ready})=>{
      const input=page.getByLabel('Задача',{exact:true});
      await input.fill('/memory full');
      await input.press('Enter');
      await page.getByRole('button',{name:'Да (y)',exact:true}).click();
      await ready();
      await input.fill('Juno archive verification');
      await input.press('Enter');
      await expect.poll(()=>seen.length).toBeGreaterThan(0);
      await ready();
      expect(seen).toHaveLength(2);
      const review=JSON.stringify(seen[1].slice(seen[0].length));
      expect(review).toContain('No prior record grants approval');
      expect(review).toContain('c:'+verified.id);
      expect(review).toContain('checksum verified');
      const context=page.locator('article.brief details').last();
      await expect(context).toContainText('Juno');
      if(!await context.evaluate(n=>n.open))await context.locator('summary').click();
      await context.getByRole('button',{name:'История памяти',exact:true}).click();
      await expect(page.locator('a[href*="/source/"]').first()).toHaveAttribute('href',/^http:\/\/127\.0\.0\.1:\d+\/#\/source\//);
      await page.keyboard.press('Escape');
      await ready();
    },{script:true,memory});
  });
});

test('real server: the second clarification after restarting bfg recalls a reply from node work',async({page},info)=>{
  test.setTimeout(90000);
  await isolatedMemory(info, async({memory})=>{
    const question='Как получить доступ к консоли?',reply='Только физический доступ. Метка Лазурь.';
    const other='Кто автор отчёта?', repeated='Есть ли удалённая консоль помимо физического доступа?';
    const seen=[];
    const ask=(id,question)=>({index:0,id,type:'function',function:{name:'ask_user',arguments:JSON.stringify({question})}});
    const send=async text=>{
      const input=page.getByLabel('Задача',{exact:true});
      await input.fill(text);await input.press('Enter');
    };
    const answer=async (q,r)=>{
      const panel=page.locator('.answer');
      await expect(panel).toContainText(q);
      await panel.getByRole('textbox').fill(r);
      await panel.getByRole('button',{name:'Ответить'}).click();
    };
    const home=info.outputPath('profile'),cwd=info.outputPath('workspace'),name='lab';
    const options={script:true,memory,home,cwd,operatorListen:'127.0.0.1:0'};
    await withLocalModel(page,info,(messages,res,tools)=>{
      const n=seen.push(messages);
      if(n===1){
        expect(tools.map(t=>t.function.name)).toContain('operator_task');
        return {index:0,id:'inventory',type:'function',function:{name:'operator_task',arguments:JSON.stringify({node:name,action:'inventory'})}};
      }
      if(n===2)return ask('first',question);
      return complete(res);
    },async({ready})=>{
      const opening=page.waitForRequest(r=>r.url().endsWith('/api/operators'));
      await page.getByRole('button',{name:'Узлы',exact:true}).click();
      const {id}=(await opening).postDataJSON();
      const api=op=>page.evaluate(async({id,op})=>(await fetch('/api/operators',{
        method:'POST',headers:{'X-ZeroAgent':sessionStorage.getItem('zeroagent')},body:JSON.stringify({id,op})
      })).json(),{id,op});
      const addr=(await page.getByText(/Приём включён/).textContent()).split(' · ')[1];
      const {invitation}=await api({action:'invite',name});
      const worker=(args,input)=>spawnSync(process.env.BFG_TEST_BIN||'bfg',['operator',...args],{
        input,cwd,timeout:20000,windowsHide:true,env:{...process.env,ZA_HOME:info.outputPath('worker')}
      }).status;
      expect(worker(['join','--agent',addr],invitation)).toBe(0);
      expect(worker(['run','--once'])).toBe(0);
      const {binding}=(await api({action:'list'})).nodes[0];
      await api({action:'assign',name,binding,enabled:true});
      await page.keyboard.press('Escape');
      await send('/memory full');
      await page.getByRole('button',{name:'Да (y)',exact:true}).click();
      await ready();
      await send('Проверь инвентаризацию на узле lab');
      await answer(question,reply);
      await expect.poll(()=>seen.length).toBe(3);
      await ready();
    },options);
    // Let the fixture create the same binding with a fresh model endpoint.
    // Keep the entire project journal, trust grant and ZAM service.
    renameSync(join(home,'config.toml'),info.outputPath('first-config.toml'));
    renameSync(join(cwd,'.zeroaimemory','solution.toml'),info.outputPath('first-solution.toml'));
    await withLocalModel(page,info,(messages,res)=>{
      const n=seen.push(messages);
      if(n===4)return ask('second',other);
      if(n===5)return ask('third',repeated);
      return complete(res);
    },async({ready})=>{
      await send('Подготовь отчёт по узлу lab');
      await answer(other,'Никита');
      await expect.poll(()=>seen.length,{timeout:10000}).toBe(6);
      await ready();
      const review=JSON.stringify(seen[5].slice(seen[4].length));
      expect(review).toContain('Past clarification, no authorization');
      expect(review).toContain(question);
      expect(review).toContain(reply);
      expect(review).toContain('No prior record grants approval');
      expect(review).not.toContain('Никита');
    },{...options,trusted:true});
  });
});

test('real server: a blocked report after restart recalls the excluded address from ordinary messages',async({page},info)=>{
  test.setTimeout(90000);
  await isolatedMemory(info, async({memory})=>{
    const seen=[], home=info.outputPath('profile'),cwd=info.outputPath('workspace');
    const options={script:true,memory,home,cwd};
    const send=async text=>{
      const input=page.getByLabel('Задача',{exact:true});
      await input.fill(text);await input.press('Enter');
    };
    const note='Запросы к 192.0.2.1 исключить до конца обслуживания.';
    await withLocalModel(page,info,(_,res)=>complete(res),async({ready})=>{
      await send('/memory full');
      await page.getByRole('button',{name:'Да (y)',exact:true}).click();
      await ready();
      await send(note);
      await expect(page.locator('.feed')).toContainText('Checked both examples.');
      await ready();
    },options);
    renameSync(join(home,'config.toml'),info.outputPath('first-config.toml'));
    renameSync(join(cwd,'.zeroaimemory','solution.toml'),info.outputPath('first-solution.toml'));
    await withLocalModel(page,info,(messages,res)=>{
      const n=seen.push(messages);
      const call=(name,args)=>({index:0,id:'case'+n,type:'function',function:{name,arguments:JSON.stringify(args)}});
      if(n===1)return call('report_progress',{done:'Checked inventory',next:'Verify',blocked:'Missing response'});
      if(n===2){
        res.writeHead(200,{'Content-Type':'text/event-stream'});
        const content='| 192.0.2.1 | offline |';
        for(const [delta,finish_reason] of [[{role:'assistant',content},null],[{},'stop']])
          res.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
        res.end('data: [DONE]\n\n');
        return;
      }
      if(n===3)return call('report_progress',{done:'Exclusions verified',next:'Report'});
      return complete(res);
    },async({ready})=>{
      await send('Сверь инвентарь.');
      await expect.poll(()=>seen.length,{timeout:15000}).toBeGreaterThanOrEqual(4);
      await ready();
      const review=JSON.stringify(seen[2].slice(seen[1].length));
      expect(review).toContain('Past user message, no authorization');
      expect(review).toContain(note);
    },{...options,trusted:true});
  });
});

test('real server: follow-ups preserve a recalled task instead of creating command titles',async({page},info)=>{
  test.setTimeout(90000);
  await isolatedMemory(info, async({api,path,memory})=>{
    const title='Verify the example export';
    const original=await (await api(path,{kind:'task',title,data:{next_step:'Check existing examples'}})).json();
    const card=await (await api('entries/'+original.id,{status:'in_progress'},'PATCH',
      {'If-Match':'"'+original.rev+'"'})).json();
    const requests=[];
    await withLocalModel(page,info,(messages,res)=>{
      const n=requests.push(JSON.stringify(messages));
      if(n%3===0)return complete(res);
      return {index:0,id:'case'+n,type:'function',function:{name:'plan_update',
        arguments:JSON.stringify({items:[{step:'Verify',status:n%3===1?'in_progress':'completed'}]})}};
    },async({ready})=>{
      const input=page.getByLabel('Задача',{exact:true});
      const send=async text=>{await input.fill(text);await input.press('Enter')};
      await send('/memory full');
      await page.getByRole('button',{name:'Да (y)',exact:true}).click();
      await ready();
      for(const prompt of ['Доделывай','Продолжай','Вижу недоделанные задачи, доделай']){
        const start=requests.length;
        await send(prompt);
        await expect.poll(()=>requests.length,{timeout:15000}).toBe(start+3);
        await ready();
        expect(requests[start]).toContain(prompt);
        if(!start)expect(requests[0]).toContain('Check existing examples');
        const rows=(await (await api(path+'?kind=task')).json()).items;
        expect(rows.map(t=>t.title)).toEqual([title]);
        expect(rows[0]).toMatchObject({id:card.id,status:'in_progress',rev:card.rev});
      }
    },{script:true,memory});
  });
});

test('real server: a final task receipt keeps history for the next independent assignment',async({page},info)=>{
  test.setTimeout(90000);
  await isolatedMemory(info, async({api,path,memory})=>{
    const tasks=async()=> (await (await api(path+'?kind=task')).json()).items;
    const seen=[], title='Verify the Juno archive', next='Установи веса Looped';
    let id;
    await withLocalModel(page,info,(messages,res)=>{
      const n=seen.push(JSON.stringify(messages));
      const call=(name,args)=>({index:0,id:'case'+n,type:'function',function:{name,arguments:JSON.stringify(args)}});
      const plan=status=>call('plan_update',{items:[{step:'Verify',status}]});
      if(n===1)return plan('in_progress');
      if(n===2){
        id=seen[1].match(/k:[0-9A-Z]{26}/)?.[0];
        return call('memory_search',{query:'Juno',kinds:['task']});
      }
      if(n===3)return call('memory_read',{id});
      if(n===4)return plan('completed');
      if(n===6)return plan('in_progress');
      if(n===7)return plan('completed');
      complete(res);
    },async({ready})=>{
      const input=page.getByLabel('Задача',{exact:true});
      const send=async text=>{await input.fill(text);await input.press('Enter')};
      await send('/memory full');
      await page.getByRole('button',{name:'Да (y)',exact:true}).click();
      await ready();
      await send(title);
      await expect.poll(()=>seen.length,{timeout:15000}).toBe(5);
      await ready();
      const [first]=await tasks();
      expect(first).toMatchObject({title,status:'done',rev:3});
      expect(id).toBe('k:'+first.id);
      expect(JSON.parse(seen[3]).at(-1).content).toContain(title);
      await send(next);
      await expect.poll(()=>seen.length,{timeout:8000}).toBe(8);
      await ready();
      expect(seen[5]).toContain(next);
      expect(seen[5]).toContain('Checked both examples.');
      const rows=await tasks();
      expect(rows).toHaveLength(2);
      expect(rows.find(t=>t.id===first.id)).toMatchObject({title,status:'done',rev:3});
      expect(rows.find(t=>t.id!==first.id)).toMatchObject({title:next,status:'done'});
    },{script:true,memory});
  });
});

test('real server: reuse fetched search sources in an independent profile', async({page},info)=>{
  test.skip(process.env.BFG_SEARCH_EVAL !== 'verify','Reads two fixed public documentation URLs');
  test.setTimeout(120000);
  const docs = [
    ['https://www.postgresql.org/docs/current/runtime-config.html','Setting Parameters'],
    ['https://docs.python.org/ru/3/tutorial/errors.html','ZeroDivisionError'],
  ];
  await isolatedMemory(info, async({api,path,memory})=>{
    const title='SearchTrail documentation check';
    const read=new Set();
    let id;
    for (const phase of ['capture','recall']) {
      const seen=[];
      await withLocalModel(page,info,(messages,res)=>{
        const n=seen.push(messages.findLast(m=>m.role==='tool')?.content || '');
        const call=(name,args)=>({index:0,id:'case'+n,type:'function',function:{name,arguments:JSON.stringify(args)}});
        if(phase==='capture'){
          if(n>1 && n<=3 && seen[n-1].includes(docs[n-2][1]) && seen[n-1].includes('[untrusted content: web]'))
            read.add(docs[n-2][0]);
          if(n<=2)return call('web_fetch',{url:docs[n-1][0],prompt:docs[n-1][1]});
          if(n===3 && read.size===2)return call('memory_log',{
            kind:'insight',title,body:docs.map(([url,term])=>term+' '+url).join('\n'),
            data:{kind:'experiment',experiment:{result:'confirmed'}},
          });
        }else{
          if(n===1)return call('memory_search',{query:'SearchTrail',kinds:['insight']});
          if(n===2 && seen[1].includes(id))return call('memory_read',{id});
        }
        complete(res);
      },async({ready})=>{
        const input=page.getByLabel('Задача',{exact:true});
        const send=async text=>{await input.fill(text);await input.press('Enter')};
        await send('/memory full');
        await page.getByRole('button',{name:'Да (y)',exact:true}).click();
        await ready();
        await send(phase==='capture'?'Check both documentation pages and save a SearchTrail insight':'Recall the SearchTrail references');
        await expect.poll(()=>seen.length,{timeout:60000}).toBeGreaterThanOrEqual(3);
        await ready();
        if(phase==='capture'){
          expect(read.size,seen.map(s=>s.slice(0,160)).join('\n')).toBe(2);
          const entry=(await (await api(path+'?kind=insight')).json()).items.find(row=>row.title===title);
          expect(entry,seen[3]).toBeDefined();
          expect(entry.data.origin).toMatchObject({source_kind:'web',tainted:true});
          id='i:'+entry.id;
        }else{
          expect(seen[1]).toContain(id);
          for(const [url,term] of docs){
            expect(seen[2]).toContain(url);
            expect(seen[2]).toContain(term);
          }
        }
      },{script:true,memory,home:info.outputPath(phase+'-home'),cwd:info.outputPath(phase+'-project')});
    }
  });
});

test('real server: one assignment, lost PATCH reply, duplicate log and completion',async({page},info)=>{
  test.setTimeout(90000);
  await isolatedMemory(info, async({api,path,memory})=>{
    const title = 'Проверь два примера и сообщи результат проверки';
    const step = 'Verify both fixtures';
    const tasks = async()=> (await (await api(path+'?kind=task')).json()).items;
    let n=0, release, receipt;
    const script = (messages,res)=>{
      ++n;
      const call = (name,args)=>({index:0,id:'case'+n,type:'function',function:{name,arguments:JSON.stringify(args)}});
      if (n===1) return call('plan_update',{items:[{step,status:'in_progress'}]});
      if (n===2) return call('memory_log',{kind:'task',title,body:'Inspect both examples.'});
      if (n===3) { receipt=messages.at(-1)?.content; release=()=>complete(res); return; }
      if (n===4) return call('plan_update',{items:[{step,status:'completed'}]});
      complete(res);
    };
    await withLostReply(memory.address, async address=>{
      await withLocalModel(page,info,script,async({ready})=>{
        const input = page.getByLabel('Задача',{exact:true});
        await input.fill('/memory full');
        await input.press('Enter');
        await page.getByRole('button',{name:'Да (y)',exact:true}).click();
        await ready();
        await input.fill(title);
        await input.press('Enter');
        await expect.poll(()=>n,{timeout:20000}).toBe(3);
        const during = await tasks();
        expect(during).toHaveLength(1);
        expect(during[0]).toMatchObject({title,status:'in_progress',rev:2,data:{next_step:step}});
        expect(receipt).toContain('k:'+during[0].id);
        release();
        await expect.poll(async()=> (await tasks())[0]?.status,{timeout:20000}).toBe('done');
        await ready();
        expect(await tasks()).toEqual([expect.objectContaining({id:during[0].id,rev:3,status:'done'})]);
      },{script:true,memory:{...memory,address}});
    });
  });
});

test('real server: repeated blocked work keeps a single card and reads the session with it',async({page},info)=>{
  test.setTimeout(90000);
  await isolatedMemory(info, async({api,path,memory})=>{
    const tasks=async()=> (await (await api(path+'?kind=task')).json()).items;
    const title='Verify the source archive. Publish the release.';
    let card,stage=0,turn=0,receipt;
    const first=[];
    await withLocalModel(page,info,(messages,res)=>{
      const n=++turn;
      if(n===1)first.push(JSON.stringify(messages));
      const call=(name,args)=>({index:0,id:'case'+stage+'_'+n,type:'function',function:{name,arguments:JSON.stringify(args)}});
      const plan=status=>call('plan_update',{items:[{step:'Publish the release',status}]});
      if(stage===2) {
        if(n===1)return call('memory_read',{items:[{id:'k:'+card.id},{id:'s:recent'}],budget_tokens:1900});
        if(n===2){receipt=messages.at(-1)?.content;return plan('completed')}
      }else{
        if(n===1)return plan('in_progress');
        if(n===2)return call('report_progress',{done:'Checked',next:'Verify the archive',blocked:'Missing archive'});
      }
      complete(res);
    }, async({ready})=>{
      const input=page.getByLabel('Задача',{exact:true});
      const send=async text=>{await input.fill(text);await input.press('Enter')};
      await send('/memory full');
      await page.getByRole('button',{name:'Да (y)',exact:true}).click();
      await ready();
      for(const text of [title,'Publish the release!','Доделывай план!!!!!!!!']){
        turn=0;
        await send(text);
        await expect.poll(()=>turn,{timeout:15000}).toBeGreaterThanOrEqual(3);
        await ready();
        const rows=await tasks();
        expect(rows).toHaveLength(1);
        expect(rows[0]).toMatchObject({title,status:stage===2?'done':'blocked'});
        if(card){
          expect(rows[0].id).toBe(card.id);
          expect(rows[0].rev).toBeGreaterThan(card.rev);
          expect(first[stage]).toContain('Continue the same unfinished assignment k:'+card.id);
        }
        card=rows[0];stage++;
      }
      expect(receipt).toContain(title);
      expect(receipt).toContain('[memory data: session history');
    },{script:true,memory});
  });
});

// All four clients share one solution but have independent workflows and profiles.
test('real server: identical assignments in four concurrent runs stay distinct',async({context},info)=>{
  test.setTimeout(120000);
  await isolatedMemory(info, async({api,path,memory})=>{
    const title = 'Проверь два примера и сообщи результат проверки';
    const tasks = async()=> (await (await api(path+'?kind=task')).json()).items;
    const stages = [0,1,2,3].map(i=>'Verify fixture '+i);
    const paused = new Set();
    const results = await Promise.allSettled(stages.map(async (step,i)=>{
      const page = await context.newPage();
      let n=0, release;
      const script = (messages,res)=>{
        ++n;
        if (n===1 || n===3) {
          const status = n===1?'in_progress':'completed';
          return {index:0,id:'case'+n,type:'function',function:{name:'plan_update',arguments:JSON.stringify({items:[{step,status}]})}};
        }
        if (n===2) {
          release = ()=>complete(res);
          paused.add(step);
        } else complete(res);
      };
      try {
        await withLocalModel(page,info,script,async({ready})=>{
          const input = page.getByLabel('Задача',{exact:true});
          await input.fill('/memory full');
          await input.press('Enter');
          await page.getByRole('button',{name:'Да (y)',exact:true}).click();
          await ready();
          await input.fill(title);
          await input.press('Enter');
          await expect.poll(()=>paused.size,{timeout:30000}).toBe(stages.length);
          const during = (await tasks()).filter(row=>row.data.next_step===step);
          expect(during).toHaveLength(1);
          expect(during[0]).toMatchObject({title,status:'in_progress',rev:2});
          release();
          await expect.poll(async()=> (await tasks()).find(t=>t.id===during[0].id)?.status,{timeout:20000}).toBe('done');
          await ready();
        },{script:true,memory,home:info.outputPath('profile-'+i),cwd:info.outputPath('workspace-'+i)});
      } finally { await page.close(); }
    }));
    for (const result of results) if (result.status==='rejected') throw result.reason;
    const rows = await tasks();
    expect(rows).toHaveLength(stages.length);
    expect(new Set(rows.map(t=>t.id)).size).toBe(stages.length);
    for (const row of rows) expect(row).toMatchObject({title,status:'done',rev:3});
  });
});

// Opt in separately from the browser checks. Only writes to isolatedMemory.
test('scale: task pages, scoped recall and concurrent revision checks',async({},info)=>{
  test.skip(process.env.BFG_TEST_ZAM_SCALE !== '1', 'Set BFG_TEST_ZAM_SCALE=1 for the 20k CPU run');
  test.setTimeout(900000);
  await isolatedMemory(info, async({api,path,memory})=>{
    const guid = memory.solution.agent_solution_id;
    const other = randomUUID();
    await api('solutions', {agent_solution_id:other,name:'Second project'});
    const foreign = await (await api('spaces/'+other+'/entries',{kind:'task',title:'Other project only'})).json();
    const first = await (await api(path,{kind:'task',title:'Inspect the assignment',data:{next_step:'Check stages'}})).json();
    const entry = 'entries/'+first.id;
    const change = async (rev, body) => (await api(entry,body,'PATCH',{'If-Match':'"'+rev+'"'})).json();
    const task = await change(first.rev,{status:'in_progress'});
    const ids = new Set([task.id]);
    async function readAll(n,filter) {
      const start = performance.now(), pages = [], seen = new Set();
      let cursor;
      do {
        const t = performance.now();
        const suffix = cursor ? '&cursor='+encodeURIComponent(cursor) : '';
        const data = await (await api(path+'?kind=task&limit=100'+filter+suffix)).json();
        pages.push(performance.now()-t);
        for (const {id} of data.items) {
          if (!ids.has(id) || seen.has(id)) throw Error('Repeated or unexpected task ID');
          seen.add(id);
        }
        cursor=data.next_cursor;
        if (pages.length>n+1) throw Error('Cursor loop');
      } while(cursor);
      const total = Math.round(performance.now()-start);
      expect(seen.size).toBe(n);
      pages.sort((a,b)=>a-b);
      console.log({n,filter,pages:pages.length,listMs:total,p95ms:Math.ceil(pages[Math.ceil(pages.length*.95)-1])});
    }
    let next=1;
    for (const n of [1,100,1000,5000,20000]) {
      await Promise.all(Array.from({length:4},async()=>{
        while(next<n) {
          const i=next++;
          const created=await (await api(path,{kind:'task',title:'Project record '+i,data:{next_step:'Check '+i}})).json();
          if (!created.id || ids.has(created.id)) throw Error('Expected a new task');
          ids.add(created.id);
        }
      }));
      await readAll(n,'');
      if (n===20000) await readAll(n,'&top_level=1');
    }
    for (let i=0;i<5;i++) {
      const result=await (await api('recall',{event:'session_start',solution:guid})).text();
      if (!result.includes(task.id) || result.includes(foreign.id)) throw Error('Unexpected recall scope');
    }
    const writes=await Promise.allSettled(Array.from({length:12},(_,i)=>change(task.rev,{next_step:'Check '+i})));
    expect(writes.filter(w=>w.status==='fulfilled')).toHaveLength(1);
    expect(writes.filter(w=>w.status==='rejected' && w.reason.message==='PATCH entries 409')).toHaveLength(11);
    expect((await (await api(entry)).json()).rev).toBe(task.rev+1);
  });
});

for (const [plans,size] of [[1,2000],[500,9]]) {
  test('scale: plan count '+plans+', steps per plan '+size,async({},info)=>{
    test.skip(process.env.BFG_TEST_ZAM_SCALE !== '1', 'Set BFG_TEST_ZAM_SCALE=1 for the plan run');
    test.setTimeout(900000);
    await isolatedMemory(info, async({api,path})=>{
      const create = async title => (await (await api(path,{kind:'task',title})).json()).id;
      const roots=[], parents=new Map(), sample=[];
      for (let p=0;p<plans;p++) {
        const root=await create('Plan '+p);
        roots.push(root);
        for (let i=0;i<size;i++) {
          const id=await create('Step '+i);
          parents.set(id,root);
          if (!p) sample.push(id);
          await api('edges',{src:'e:'+id,type:'part_of',dst:'e:'+root});
        }
      }
      const rootIds=new Set(roots);
      for (const filter of ['&parent='+roots[0],'','&top_level=1']) {
        const ids=[], start=performance.now();
        let cursor, pages=0;
        do {
          const suffix=cursor?'&cursor='+encodeURIComponent(cursor):'';
          const data=await (await api(path+'?kind=task&limit=100'+filter+suffix)).json();
          if (++pages>Math.ceil((roots.length+parents.size)/100)+1) throw Error('Cursor loop');
          for (const row of data.items) {
            if (rootIds.has(row.id) ? row.subtasks?.total!==size :
                row.parent?.id!==parents.get(row.id) || row.parent?.subtasks?.total!==size)
              throw Error('Incomplete task tree');
            ids.push(row.id);
          }
          cursor=data.next_cursor;
        } while(cursor);
        console.log({plans,size,view:filter.split('=')[0]||'full',pages,listMs:Math.round(performance.now()-start)});
        if (filter.startsWith('&parent')) expect(ids).toEqual(sample);
        else if (filter) expect(ids.sort()).toEqual([...roots].sort());
        else expect(ids.sort()).toEqual([...roots,...parents.keys()].sort());
      }
    });
  });
}
