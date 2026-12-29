import {test,expect} from '@playwright/test';
import {spawnSync} from 'node:child_process';
import {mkdirSync,readFileSync,readdirSync,writeFileSync} from 'node:fs';
import {join} from 'node:path';
import {createHash,randomUUID} from 'node:crypto';
import {withLocalModel} from './test-model.js';

test('project context and staged bytes survive switching to a node',async({page},info)=>{
  test.setTimeout(80000);
  const btn=name=>page.getByRole('button',{name,exact:true});
  const name='lab',temp=info.outputPath('node-temp');
  const path='catalog-'+randomUUID()+'.html';
  const data=Buffer.from('<html>Тест '+randomUUID()+'x'.repeat(80000)+'</html>');
  const sha256=createHash('sha256').update(data).digest('hex');
  let step=0,names,history,detail,receipt;
  await withLocalModel(page,info,(messages,res,tools)=>{
    step++;
    const call=(name,args)=>({index:0,id:'case'+step,type:'function',function:{name,arguments:JSON.stringify(args)}});
    if(step===2){
      history=JSON.stringify(messages);
      names=tools.map(t=>t.function.name);
      return call('project_file',{path});
    }
    if(step===3){
      detail=messages.at(-1).content;
      return call('operator_task',{action:'upload',node:name,path,sha256});
    }
    if(step===4)receipt=messages.at(-1).content;
    const content=step===1?'Страница готова, файл '+path:'Ответ принят';
    res.writeHead(200,{'Content-Type':'text/event-stream'});
    for(const [delta,finish_reason] of [[{role:'assistant',content},null],[{},'stop']])
      res.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
    res.end('data: [DONE]\n\n');
  },async({cwd,ready})=>{
    mkdirSync(temp,{recursive:true});
    writeFileSync(join(cwd,path),data);
    const worker=(args,input)=>spawnSync(process.env.BFG_TEST_BIN||'bfg',['operator',...args],{
      input,cwd,timeout:25000,windowsHide:true,env:{...process.env,TEMP:temp,TMP:temp,TMPDIR:temp,ZA_HOME:info.outputPath('worker')}
    }).status;
    const opening=page.waitForRequest(r=>r.url().endsWith('/api/operators'));
    await btn('Узлы').click();
    const {id}=(await opening).postDataJSON();
    const api=op=>page.evaluate(async({id,op})=>(await fetch('/api/operators',{
      method:'POST',headers:{'X-ZeroAgent':sessionStorage.getItem('zeroagent')},body:JSON.stringify({id,op})
    })).json(),{id,op});
    const addr=(await page.getByText(/Приём включён/).textContent()).split(' · ')[1];
    const {invitation}=await api({action:'invite',name});
    expect(worker(['join','--agent',addr],invitation)).toBe(0);
    const tick=()=>worker(['run','--once']);
    expect(tick()).toBe(0);
    const {revision,nodes}=await api({action:'list'});
    expect(nodes).toHaveLength(1);
    await api({action:'manage',revision,edit:{kind:'override',names:[name],mode:'auto'}});
    await page.keyboard.press('Escape');

    const send=async text=>{
      await page.getByLabel('Задача',{exact:true}).fill(text);
      await btn('Отправить').click();
    };
    await send('Сделай страницу каталога');
    await expect(page.locator('.feed')).toContainText(path);
    await ready();
    await send('Опубликуй эту страницу на узле lab');
    await expect.poll(()=>step,{timeout:10000}).toBeGreaterThan(1);
    expect(history).toContain(path);
    expect(names).toEqual(expect.arrayContaining(['project_file','operator_task','read','edit']));
    expect(names).not.toContain('bash');
    await expect.poll(()=>{
      if(step===3)expect(tick()).toBe(0);
      return step;
    },{timeout:25000,intervals:[300,650]}).toBeGreaterThanOrEqual(4);
    await ready();
    expect(detail).toContain(sha256);
    expect(receipt).toContain(sha256);
    const files=readdirSync(temp).filter(x=>x.endsWith('.stage'));
    expect(files).toHaveLength(1);
    expect(readFileSync(join(temp,files[0])).equals(data)).toBe(true);
  },{script:true,operatorListen:'127.0.0.1:0'});
});
