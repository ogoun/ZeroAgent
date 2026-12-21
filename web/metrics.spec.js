import {test,expect} from '@playwright/test';
import {existsSync,mkdirSync,readFileSync,writeFileSync} from 'node:fs';
import {join} from 'node:path';
import {spawnSync} from 'node:child_process';
import {createServer} from 'node:http';
import {once} from 'node:events';
import {withLocalModel} from './test-model.js';

const offline=(_,res)=>res.writeHead(500).end();
const tokenPath=home=>join(home,'metrics.token');
const url=page=>new URL('/metrics',page.url()).href;

test('metrics are absent by default even if a key already exists',async({page,request},info)=>{
  await withLocalModel(page,info,offline,async({home})=>{
    expect((await request.get(url(page))).status()).toBe(404);
    expect(existsSync(tokenPath(home))).toBe(false);
  });
  const home=info.outputPath('profile');
  writeFileSync(tokenPath(home),'invalid');
  await withLocalModel(page,info,offline,async()=>{
    expect((await request.get(url(page))).status()).toBe(404);
  },{trusted:true});
});

test('bad metrics key or headless conflict stops before advertising a listener',async({},info)=>{
  const home=info.outputPath('profile');
  mkdirSync(home,{recursive:true});
  writeFileSync(tokenPath(home),'invalid');
  for(const args of [['ui','--metrics'],['daemon','--headless','--metrics'],['ui','--otlp-port','0'],['daemon','--headless','--otlp-port','4318']]){
    const r=spawnSync(process.env.BFG_TEST_BIN||'bfg',args,{
      cwd:home,env:{...process.env,ZA_HOME:home},encoding:'utf8',timeout:5000,windowsHide:true
    });
    expect(r.error).toBeUndefined();
    expect(r.status).toBeGreaterThan(0);
    expect(r.stdout).not.toContain('http://');
    expect(readFileSync(tokenPath(home),'utf8')).toBe('invalid');
  }
});

test('dedicated read-only scrape, real event counts, no labels, replay or restart inflation',async({page,request},info)=>{
  let key;
  async function scrape(){
    const response=await request.get(url(page),{headers:{Authorization:'Bearer '+key}});
    expect(response.status()).toBe(200);
    expect(response.headers()['cache-control']).toBe('no-store');
    expect(response.headers()['content-type']).toMatch(/^text\/plain; version=0\.0\.4/);
    const text=await response.text();
    expect(text.endsWith('\n')).toBe(true);
    const lines=text.trimEnd().split('\n'),data={};
    for(let i=0;i<lines.length;i+=3){
      const [,name,number]=lines[i+2].match(/^zeroagent_([a-z_]+) (\d+)$/);
      expect(lines[i]).toMatch(new RegExp('^# HELP zeroagent_'+name+' [a-zA-Z ,.-]+$'));
      expect(lines[i+1]).toBe('# TYPE zeroagent_'+name+' '+(name.endsWith('_total')?'counter':'gauge'));
      expect(data[name]).toBeUndefined();
      data[name]=Number(number);
    }
    return data;
  }
  await withLocalModel(page,info,(_,res)=>{
    const usage={prompt_tokens:1100,prompt_tokens_details:{cached_tokens:640},completion_tokens:10,total_tokens:1110};
    const delta={role:'assistant',content:'Ответ проверен'};
    res.writeHead(200,{'Content-Type':'text/event-stream'});
    res.end('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason:'stop'}],usage})+'\n\ndata: [DONE]\n\n');
  },async({home,ready})=>{
    key=readFileSync(tokenPath(home),'utf8');
    expect(/^[a-f0-9]{64}$/.test(key)).toBe(true);
    expect((await request.get(url(page))).status()).toBe(401);
    expect((await request.get(url(page),{headers:{Authorization:'Bearer '+key.slice(1)}})).status()).toBe(401);
    expect(await page.evaluate(async()=>(await fetch('/metrics',{headers:{'X-ZeroAgent':sessionStorage.getItem('zeroagent')}})).status)).toBe(401);
    const headers={Authorization:'Bearer '+key};
    expect((await request.get(url(page),{headers:{...headers,Origin:'https://example.invalid'}})).status()).toBe(403);
    expect((await request.get(new URL('/api/events',page.url()).href,{headers,timeout:3000})).status()).toBe(401);
    const before=await scrape();
    expect(Object.keys(before)).toHaveLength(12);
    expect(before.ui_waiting).toBe(1);
    expect(before.ui_usage_reports_total).toBe(0);
    const task=page.getByLabel('Задача',{exact:true});
    await task.fill('Пример 123456789');
    await task.press('Enter');
    await expect(page.locator('article.delta').last()).toContainText('Ответ проверен');
    await ready();
    const after=await scrape();
    expect(after.ui_events_total).toBeGreaterThan(before.ui_events_total);
    expect(after).toMatchObject({ui_active:0,ui_input_tokens_total:1100,ui_cached_tokens_total:640,
      ui_output_tokens_total:10,ui_usage_reports_total:1,ui_skipped_events_total:0});
    await page.reload();
    await ready();
    expect((await scrape()).ui_input_tokens_total).toBe(1100);
  },{metrics:true});
  await withLocalModel(page,info,offline,async({home})=>{
    expect(readFileSync(tokenPath(home),'utf8')===key).toBe(true);
    const fresh=await scrape();
    expect(Object.keys(fresh)).toHaveLength(16);
    expect(fresh).toMatchObject({scheduler_projects:1,ui_input_tokens_total:0,ui_usage_reports_total:0});
  },{metrics:true,daemon:true,trusted:true});
});

test('local OTLP exports only aggregate fields, resists redirects and leaves scraping disabled',async({page,request},info)=>{
  const messages=[];
  const collector=createServer(async(req,res)=>{
    let body='';
    for await(const part of req)body+=part;
    messages.push({method:req.method,url:req.url,headers:req.headers,body:JSON.parse(body)});
    if(messages.length===1)return res.writeHead(307,{Location:'/elsewhere'}).end();
    res.writeHead(200,{'Content-Type':'application/json'}).end('{}');
  });
  collector.listen(0,'127.0.0.1');
  await once(collector,'listening');
  try{
    await withLocalModel(page,info,offline,async({home})=>{
      expect((await request.get(url(page))).status()).toBe(404);
      expect(existsSync(tokenPath(home))).toBe(false);
      await expect.poll(()=>messages.length,{timeout:14500}).toBeGreaterThanOrEqual(2);
      for(const {method,url,headers,body} of messages){
        expect([method,url,headers['content-type']]).toEqual(['POST','/v1/metrics','application/json']);
        expect(headers.authorization).toBeUndefined();
        expect(headers.cookie).toBeUndefined();
        const resource=body.resourceMetrics[0];
        expect(resource.resource.attributes.map(a=>a.key)).toEqual(['service.name','service.instance.id']);
        expect(resource.resource.attributes[0].value.stringValue).toBe('zeroagent');
        const data=resource.scopeMetrics[0].metrics;
        expect(data).toHaveLength(16);
        for(const m of data){
          expect(m.name).toMatch(/^zeroagent_[a-z_]+$/);
          const series=m.sum??m.gauge;
          if(m.sum)expect(series).toMatchObject({aggregationTemporality:2,isMonotonic:true});
          expect(series.dataPoints[0].attributes).toBeUndefined();
          expect(series.dataPoints[0].asInt).toMatch(/^\d+$/);
          expect(series.dataPoints[0].timeUnixNano).toMatch(/^\d{19}$/);
        }
      }
      const point=i=>messages[i].body.resourceMetrics[0].scopeMetrics[0].metrics.find(m=>m.name==='zeroagent_ui_events_total').sum.dataPoints[0];
      expect(point(1).startTimeUnixNano).toBe(point(0).startTimeUnixNano);
      expect(BigInt(point(1).timeUnixNano)).toBeGreaterThan(BigInt(point(0).timeUnixNano));
      expect(Number(point(1).asInt)).toBeGreaterThan(0);
    },{daemon:true,otlpPort:collector.address().port});
  }finally{collector.closeAllConnections();collector.close()}
});
