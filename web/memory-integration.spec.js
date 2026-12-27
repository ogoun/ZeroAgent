// Optional: BFG_TEST_ZAM_SERVER and BFG_TEST_BIN must name local executables.
// No pre-existing project, server, credentials, model or external listener.
import {expect, test} from '@playwright/test';
import {spawn, spawnSync} from 'node:child_process';
import {randomBytes, randomUUID} from 'node:crypto';
import {once} from 'node:events';
import {mkdirSync, writeFileSync} from 'node:fs';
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

async function isolatedMemory(info, run) {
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
    auth = {Cookie:session.headers.get('set-cookie').split(';')[0], 'X-CSRF-Token':(await session.json()).csrf};
    const token = (await (await api('auth/tokens', {name:'Loopback test',access:'rw'})).json()).plaintext;
    if (!token) throw Error('Missing fixture token');
    auth = {Authorization:'Bearer '+token};
    const guid = randomUUID();
    const solution = await (await api('solutions', {agent_solution_id:guid,name:'Test'})).json();
    expect(solution.agent_solution_id).toBe(guid);
    await run({api, path:'spaces/'+guid+'/entries', memory:{token, solution, address:url}});
  } finally {
    if (server.exitCode === null) server.kill();
    await end;
  }
}

// Deliver every write. Lose just the first successful task PATCH response.
async function withLostReply(address, run) {
  let lost = false;
  const patches = [];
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
      if (req.method==='PATCH' && req.url.includes('/entries/')) {
        patches.push(reply.status);
        if (!lost && reply.status===200) {
          lost = true;
          res.writeHead(503, {'Content-Type':'application/json'});
          return res.end('{}');
        }
      }
      res.writeHead(reply.status, {'Content-Type':'application/json'});
      res.end(data);
    } catch { res.writeHead(502); res.end(); }
  });
  const url = 'http://'+await listen(relay);
  try { await run(url); }
  finally { relay.close(); relay.closeAllConnections(); }
  expect(lost).toBe(true);
  expect(patches).toEqual([200,200]);
}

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
      const finish = ()=>{
        res.writeHead(200,{'Content-Type':'text/event-stream'});
        for (const [delta,finish_reason] of [[{role:'assistant',content:'Checked both examples.'},null],[{},'stop']])
          res.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
        res.end('data: [DONE]\n\n');
      };
      if (n===3) { receipt=messages.at(-1)?.content; release=finish; return; }
      if (n===4) return call('plan_update',{items:[{step,status:'completed'}]});
      finish();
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
