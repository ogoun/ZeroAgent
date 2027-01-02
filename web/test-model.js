import {expect} from '@playwright/test';
import {spawn} from 'node:child_process';
import {createServer} from 'node:http';
import {createInterface} from 'node:readline';
import {mkdirSync,writeFileSync} from 'node:fs';
import {once} from 'node:events';
import {randomUUID} from 'node:crypto';

// Measure before Playwright can scroll the close button back into view for a click.
// Leave the dialog at the end so callers can also exercise dismissal there.
export async function assertPinnedClose(dialog,{requireScroll=false}={}){
  await expect.poll(()=>dialog.evaluate((d,required)=>{
    const close=d.querySelector(':scope > :first-child > button:last-of-type');
    if(!close)return 'missing dismiss button';
    const end=d.scrollHeight-d.clientHeight;
    if(required&&end<2)return 'form did not scroll';
    d.scrollTop=0;
    const top=close.getBoundingClientRect().top;
    for(const fraction of [0,0.5,1]){
      d.scrollTop=Math.round(end*fraction);
      const r=close.getBoundingClientRect();
      const target=document.elementFromPoint(r.left+r.width/2,r.top+r.height/2);
      if(Math.abs(r.top-top)>1||!close.contains(target))return {fraction,top,actual:r.top};
    }
    if(Math.abs(d.scrollTop-end)>1)return 'end is not reachable';
    return 'pinned';
  },requireScroll)).toBe('pinned');
}

export async function withLocalModel(page,info,nextTool,run,{fixturePath,offline=false,script=false,sqlx,operatorListen='off',home=info.outputPath('profile'),daemon=false,metrics=false,otlpPort,live=false,vision,slots=1,cwd=info.outputPath('workspace'),trusted=false,commits,memory,cloudFilter=false,twoModels=false,helperUrl,modelPort=0}={}) {
  await page.context().addInitScript(() => {
    if (window === window.top && !localStorage.getItem('zero.appearance.v1'))
      localStorage.setItem('zero.appearance.v1', JSON.stringify({language:'ru'}));
  });
  if(live && !process.env.BFG_TEST_LLAMA)throw new Error('BFG_TEST_LLAMA is required');
  mkdirSync(cwd,{recursive:true});
  const model='fixture';
  const key=randomUUID();
  const endpoint=createServer(async(req,res)=>{
    if((cloudFilter||helperUrl) && req.url.startsWith('/api/v1/')){
      res.setHeader('content-type','application/json');
      if(req.url==='/api/v1/spaces/knowledge/vault')
        return res.end(JSON.stringify({locked:false,items:[{id:'one',title:'fixture',data:{type:'token'}}]}));
      if(req.url==='/api/v1/vault/one?reveal=1')return res.end(JSON.stringify({secret:key}));
      return res.end('{}');
    }
    if(typeof offline==='function'?offline():offline){res.writeHead(503);return res.end()}
    if(req.url==='/props'){
      res.writeHead(200,{'Content-Type':'application/json'});
      return res.end(JSON.stringify({modalities:vision===undefined?undefined:{vision},default_generation_settings:{n_ctx:32768},total_slots:slots,model_path:'/models/Qwen3.8-27B-Q4_K_M.gguf',build_info:'b7100-abc'}));
    }
    if(req.method!=='POST'){
      res.writeHead(200,{'Content-Type':'application/json'});
      return res.end(JSON.stringify({data:[{id:model,context_length:32768}]}));
    }
    let body='';
    for await(const part of req) body+=part;
    if(req.url==='/apply-template')return res.end(JSON.stringify({prompt:'fixture'}));
    if(req.url.startsWith('/slots/'))return res.end('{}');
    if(req.url!=='/v1/chat/completions'){res.writeHead(404);return res.end();}
    const request=JSON.parse(body);
    const {messages,tools,tool_choice}=request;
    const complete=!script && messages.at(-1).role==='tool';
    const tool=complete ? null : nextTool(messages,res,tools,tool_choice,request);
    if(!complete && !tool) return; // the streaming fixture owns this response
    const events=complete ? [[{role:'assistant',content:'Ответ принят'},null],[{},'stop']] :
      [[{role:'assistant',content:null},null],[{tool_calls:[tool]},null],[{},'tool_calls']];
    res.writeHead(200,{'Content-Type':'text/event-stream'});
    for(const [delta,finish_reason] of events){
      res.write('data: '+JSON.stringify({model,choices:[{index:0,delta,finish_reason}]})+'\n\n');
    }
    res.end('data: [DONE]\n\n');
  });
  endpoint.listen(modelPort,'127.0.0.1');
  await once(endpoint,'listening');
  const env={...process.env, ZA_HOME:home,ZA_OPERATOR_LISTEN:operatorListen,LLAMA_URL:live?process.env.BFG_TEST_LLAMA:'http://127.0.0.1:'+endpoint.address().port};
  delete env.ZA_MEMORY_TOKEN;
  if(helperUrl){
    if(live||!/^http:\/\/127\.0\.0\.1:\d+$/.test(helperUrl))throw new Error('Loopback only');
    mkdirSync(home,{recursive:true});
    env.ZA_MEMORY_TOKEN=['zam',randomUUID().replaceAll('-','')].join('_');
    const cfg='[models.roles]\ntop="main"\n[[models.endpoints]]\nid="main"\nbackend="llama_cpp"\nbase_url="'+env.LLAMA_URL+'"\npool="cloud"\nkey_ref="fixture"\n[[models.endpoints]]\nid="helper"\nbackend="llama_cpp"\nbase_url="'+helperUrl+'"\npool="local"\n[memory]\nurl="'+env.LLAMA_URL+'"\n';
    writeFileSync(home+'/config.toml',cfg,{mode:0o600});
  }
  if(memory){
    if(live||twoModels||cloudFilter)throw new Error('Memory tests require the local fixture');
    mkdirSync(home,{recursive:true});
    mkdirSync(cwd+'/.zeroaimemory',{recursive:true});
    writeFileSync(cwd+'/.zeroaimemory/solution.toml','agent_solution_id="'+memory.solution.agent_solution_id+'"\nname="Test"\n',{flag:'wx'});
    env.ZA_MEMORY_TOKEN=memory.token;
    writeFileSync(home+'/config.toml','[models.roles]\ntop="fixture"\n[[models.endpoints]]\nid="fixture"\nbackend="llama_cpp"\nbase_url="'+env.LLAMA_URL+'"\npool="local"\n[memory]\nenabled=true\nurl="'+memory.address+'"\n',{flag:'wx',mode:0o600});
  }
  if(twoModels){
    if(live)throw new Error('Switch tests require the local fixture');
    mkdirSync(home,{recursive:true});
    const config='[models.roles]\ntop="first"\n'+['first','second'].map(id=>
      '[[models.endpoints]]\nid="'+id+'"\nbackend="llama_cpp"\nbase_url="'+env.LLAMA_URL+'"\npool="local"\n').join('');
    writeFileSync(home+'/config.toml',config,{flag:'wx',mode:0o600});
  }
  if(cloudFilter){
    if(live)throw new Error('Cloud privacy tests require the local fixture');
    mkdirSync(home,{recursive:true});
    env.ZA_MEMORY_TOKEN=['zam',randomUUID().replaceAll('-','')].join('_');
    writeFileSync(home+'/config.toml','[models.roles]\ntop="fixture"\n[[models.endpoints]]\nid="fixture"\nbackend="llama_cpp"\nbase_url="'+env.LLAMA_URL+'"\npool="cloud"\nkey_ref="fixture"\n[memory]\nurl="'+env.LLAMA_URL+'"\n',{flag:'wx',mode:0o600});
  }
  if(fixturePath){
    for(const k of Object.keys(env))if(k.toUpperCase()==='PATH')delete env[k];
    env.PATH=fixturePath;
  }
  delete env.ZAM_TOKEN;
  delete env.BFG_SQLX;
  if(sqlx) env.BFG_SQLX=sqlx;
  if(commits) env.ZA_LOG='za_store=debug';
  const args=[daemon?'daemon':'ui'];
  if(metrics)args.push('--metrics');
  if(otlpPort)args.push('--otlp-port',String(otlpPort));
  const server=spawn(process.env.BFG_TEST_BIN || 'bfg',args,{cwd,env,windowsHide:true});
  if(commits)createInterface({input:server.stderr}).on('line',line=>{
    const phase=/za_store_phase="?(open|resume_lookup|backup|configure|migrate|indexes|threads|close)"? elapsed_us=(\d+)/.exec(line);
    if(phase)commits.push({phase:phase[1],elapsedUs:Number(phase[2])});
    const data=/za_wal_commit_us=(\d+) transaction_before_commit_us=(\d+) jobs=\d+ durable_requested=(true|false) committed=true/.exec(line);
    if(data){
      const sample={commitUs:Number(data[1]),prepareUs:Number(data[2]),durable:data[3]==='true'};
      const frames=/log_before=(\d+) copied_before=(\d+) log_after=(\d+) copied_after=(\d+)/.exec(line);
      if(frames){
        sample.before=[Number(frames[1]),Number(frames[2])];
        sample.after=[Number(frames[3]),Number(frames[4])];
      }
      commits.push(sample);
    }
    const maintenance=/za_wal_checkpoint_us=(\d+) size=(\d+)/.exec(line);
    if(maintenance)commits.push({checkpointUs:Number(maintenance[1]),bytes:Number(maintenance[2])});
    const probe=/za_wal_probe_us=(\d+)/.exec(line);
    if(probe)commits.push({walProbeUs:Number(probe[1])});
    const store=/za_pause_store_us=(\d+)/.exec(line);
    if(store)commits.push({pauseStoreUs:Number(store[1])});
  });
  const exit=once(server,'exit');
  const lines=createInterface({input:server.stdout})[Symbol.asyncIterator]();
  try{
    await page.goto((await lines.next()).value);
    const pin=(await lines.next()).value.match(/\d{8}/)[0];
    await page.getByLabel('Одноразовый код').fill(pin);
    await page.getByText('Подключиться →').click();
    const ready=async()=>expect(page.locator('.badge')).toHaveText('Готов к работе');
    await ready();
    if(helperUrl&&!trusted){
      // The loopback Vault exists only for our cloud fixture's API key.
      const menu=page.getByLabel('Меню',{exact:true});
      if(await menu.isVisible())await menu.click();
      // Older versions in the privacy migration tests used the original label.
      await page.getByRole('button',{name:/^Подключить Zero(?:AI|Agent)Memory$/}).click();
      await page.getByRole('button',{name:'Работать без памяти',exact:true}).click();
      await page.getByText('Да (y)').click();
      await ready();
    }
    if(trusted!==null){
    await page.getByLabel('Режим работы').selectOption('auto');
    await expect(page.getByLabel('Режим работы')).toHaveValue('auto');
    const menu=page.getByLabel('Меню',{exact:true});
    if(await menu.isVisible())await menu.click();
    await page.getByRole('button',{name:'Доверие',exact:true}).click();
    const start=performance.now(),from=commits?.length;
    let confirmed=false;
    try{
      if(trusted)await expect(page.locator('.feed')).toContainText('Текущий набор файлов уже проверен и принят.');
      else await page.getByText('Да (y)').click();
      await ready();
      confirmed=true;
    }finally{
      if(commits)console.log('trust timing',JSON.stringify({confirmed,ms:performance.now()-start,transactions:commits.slice(from)}));
    }
    }
    let crashed=false;
    const crash=async()=>{
      expect(server.kill()).toBe(true);
      await exit;
      crashed=true;
    };
    await run({cwd,home,ready,endpointUrl:env.LLAMA_URL,crash});
    if(crashed)return;
    expect(await page.locator('.composer .attachment').count(),
      'Remove or send the test attachment before /exit').toBe(0);
    await page.getByLabel('Задача',{exact:true}).fill('/exit');
    await page.getByLabel('Отправить',{exact:true}).click();
    expect((await exit)[0]).toBe(0);
  }finally{
    if(server.exitCode===null) server.kill();
    endpoint.closeAllConnections();
    endpoint.close();
  }
}
