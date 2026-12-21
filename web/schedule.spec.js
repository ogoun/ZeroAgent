import {test, expect} from '@playwright/test';
import {spawn,spawnSync} from 'node:child_process';
import {once} from 'node:events';
import {withLocalModel} from './test-model.js';
import {mkdirSync, writeFileSync, readdirSync, readFileSync, existsSync, symlinkSync, unlinkSync, chmodSync, linkSync} from 'node:fs';
import {resolve} from 'node:path';

function sandbox(info) {
  const home=info.outputPath('profile'), cwd=info.outputPath('workspace');
  mkdirSync(cwd,{recursive:true});
  const env={...process.env,ZA_LANG:'ru', ZA_HOME:home,LLAMA_URL:process.env.BFG_TEST_LLAMA || 'http://127.0.0.1:1'};
  delete env.ZA_MEMORY_TOKEN;
  delete env.ZAM_TOKEN;
  function cli(args,input='',success=true) {
    const r=spawnSync(process.env.BFG_TEST_BIN || 'bfg',args,{cwd,env,encoding:'utf8',input,windowsHide:true,timeout:85000});
    const text=r.stdout+'\n'+r.stderr;
    expect(r.status===0,text).toBe(success);
    return text;
  }
  return {cli,cwd,home,env};
}

test('scheduler crash stops a claimed job without retrying its effects',async ({page},info)=>{
  test.setTimeout(45000);
  let requests=0;
  await withLocalModel(page,info,(_messages,response)=>{
    requests++;
    response.writeHead(200,{'Content-Type':'text/event-stream'});
    response.write(': waiting for simulated crash\n\n');
  },async({endpointUrl})=>{
    const {cli,cwd,env}=sandbox(info);
    env.LLAMA_URL=endpointUrl;
    const at=new Date(Date.now()+3000);
    cli(['schedule','add','--at',at.toISOString(),'summarize'],'y\n');
    await new Promise(done=>setTimeout(done,Math.max(0,at-Date.now())));
    const worker=spawn(env.BFG_TEST_BIN||'bfg',['schedule','tick'],{cwd,env,windowsHide:true,stdio:'ignore'});
    const closed=once(worker,'close');
    try {
      await expect.poll(()=>requests,{timeout:15000}).toBe(1);
      expect(cli(['schedule','tick'])).toContain('другим процессом');
      expect(cli(['schedule','history'])).toContain('running');
      expect(requests).toBe(1);
    } finally {
      if(worker.exitCode===null && worker.signalCode===null)worker.kill('SIGKILL');
      await closed;
    }
    expect(cli(['schedule','tick'])).toContain('неизвестным результатом');
    expect(cli(['schedule','list'])).toContain('paused');
    expect(cli(['schedule','tick'])).not.toContain('scheduled_at');
    expect(cli(['schedule','history']).match(/unknown/g)).toHaveLength(1);
    expect(requests).toBe(1);
  },{script:true});
});

test('checkpoint purge previews, rejects links and preserves journal and workspace',async ({},info)=>{
  const {cli,cwd,home}=sandbox(info);
  cli(['trust','--project','.']);
  const projects=resolve(home,'projects');
  const ids=readdirSync(projects);
  expect(ids).toHaveLength(1);
  const journal=resolve(projects,ids[0]);
  const dir=resolve(journal,'checkpoints');
  mkdirSync(resolve(dir,'repo.git','objects'),{recursive:true});
  const sample=resolve(dir,'repo.git','objects','sample');
  const outside=resolve(cwd,'keep.txt');
  writeFileSync(sample,'abc');
  chmodSync(sample,0o444);
  writeFileSync(outside,'user document');
  const cmd=['checkpoints','prune'];
  expect(cli(cmd)).toContain('Файлов 1, байт 3');
  expect(cli([...cmd,'--all'],'\n')).toContain('Очистка отменена');
  expect(readFileSync(sample,'utf8')).toBe('abc');
  const link=resolve(dir,'linked');
  symlinkSync(cwd,link,process.platform==='win32'?'junction':'dir');
  expect(cli([...cmd,'--all'],'y\n',false)).toContain('ссылка');
  unlinkSync(link);
  expect(cli([...cmd,'--all'],'y\n')).toContain('очищено');
  expect(existsSync(dir)).toBe(false);
  expect(readFileSync(outside,'utf8')).toBe('user document');
  expect(cli(cmd)).toContain('отсутствует');
  expect(cli(['audit','--project','.'])).toContain('checkpoint.prune');
});

test('scheduler approval, pause, recovery and trusted files', async ({},info)=>{
  const {cli,cwd}=sandbox(info);
  const cron=['schedule','add','--cron','0 9 * * 1-5','--timezone','Europe/Moscow','summary'];
  expect(cli([...cron,'--dry-run']).match(/\[Europe\/Moscow\]/g)).toHaveLength(5);
  expect(cli(cron,'y\n',false)).toContain('/trust');
  cli(['trust','--project','.']);
  expect(cli(cron,'\n')).toContain('[y/N]');
  expect(cli(['schedule','list'])).toContain('Нет заданий');
  expect(cli([...cron,'--daily-tokens','0'],'y\n',false)).toContain('положительные лимиты');
  expect(cli([...cron,'--daily-tokens','42000'],'y\n')).toContain('Задание 1 добавлено');
  expect(cli(['schedule','list'])).toContain('42000 токенов за 24 часа');
  expect(cli(['schedule','pause','1'])).toContain('paused');
  cli(['schedule','resume','1'],'n\n');
  expect(cli(['schedule','list'])).toContain('paused');
  expect(cli(['schedule','resume','1'],'y\n')).toContain('возобновлено');
  cli(['schedule','remove','1'],'y\n');
  expect(cli(['schedule','list'])).toContain('Нет заданий');
  const at=new Date(Date.now()+3000);
  cli(['schedule','add','--at',at.toISOString(),'summarize'],'y\n');
  writeFileSync(resolve(cwd,'AGENTS.md'),'changed');
  cli(['trust','--project','.']);
  await new Promise(resolve=>setTimeout(resolve,Math.max(0,at-Date.now())));
  expect(cli(['schedule','tick'])).toContain('refused');
  expect(cli(['schedule','list'])).toContain('paused');
  cli(['schedule','tick']);
  expect(cli(['schedule','history']).match(/refused/g)).toHaveLength(1);
});

test('watched file requires consent, follows resume, refuses link swaps and trust changes', async ({},info)=>{
  const {cli,cwd,home}=sandbox(info);
  const until=new Date(Date.now()+360000).toISOString();
  const add=['schedule','add','--on-change','data/notes.txt','--until',until,'--max-fires','3','summarize'];
  expect(cli([...add,'--dry-run'])).toContain('Файл не читался');
  expect(cli(add,'y\n',false)).toContain('/trust');
  cli(['trust','--project','.']);
  expect(cli(add,'\n')).toContain('[y/N]');
  expect(cli(['schedule','list'])).toContain('Нет заданий');
  const folder=resolve(cwd,'data'), file=resolve(folder,'notes.txt');
  mkdirSync(folder);
  writeFileSync(file,'alpha');
  expect(cli(add,'y\n')).toContain('Задание 1 добавлено');
  expect(cli(['schedule','calendar'])).toContain('Конец наблюдения');
  cli(['schedule','pause','1']);
  writeFileSync(file,'beta');
  cli(['schedule','resume','1'],'y\n');
  expect(cli(['schedule','tick'])).not.toContain('scheduled_at');
  expect(cli(['schedule','list'])).toContain('осталось срабатываний 3');
  const outside=resolve(home,'other.txt');
  writeFileSync(outside,'outside');
  unlinkSync(file);
  linkSync(outside,file);
  expect(cli(['schedule','tick'])).toContain('watch-file');
  expect(cli(['schedule','list'])).toContain('paused');
  unlinkSync(file);
  writeFileSync(file,'gamma');
  cli(['schedule','resume','1'],'y\n');
  writeFileSync(resolve(cwd,'AGENTS.md'),'changed');
  writeFileSync(file,'delta');
  await expect.poll(()=>cli(['schedule','tick'])).toContain('watch-refused');
  expect(cli(['schedule','history'])).not.toContain('done');
  expect(readFileSync(outside,'utf8')).toBe('outside');
});

test('watched file starts the running model once after a real change',async ({},info)=>{
  test.skip(!process.env.BFG_TEST_LLAMA);
  test.setTimeout(110000);
  const {cli,cwd}=sandbox(info);
  cli(['trust','--project','.']);
  const file=resolve(cwd,'notes.txt');
  writeFileSync(file,'initial');
  const end=new Date(Date.now()+300000).toISOString();
  cli(['schedule','add','--on-change','notes.txt','--until',end,
    'Прочитай изменившийся файл и ответь только его содержимым без пояснения.'],'y\n');
  expect(cli(['schedule','tick'])).not.toContain('scheduled_at');
  writeFileSync(file,'initial');
  expect(cli(['schedule','tick'])).not.toContain('scheduled_at');
  writeFileSync(file,'SIGNAL-3715');
  const answer=cli(['schedule','tick']);
  expect(answer).toContain('SIGNAL-3715');
  expect(answer).toContain('done');
  expect(answer).toMatch(/Токенов за запуск [1-9]/);
  writeFileSync(file,'another change');
  expect(cli(['schedule','tick'])).not.toContain('scheduled_at');
  expect(cli(['schedule','history']).match(/done/g)).toHaveLength(1);
  expect(cli(['schedule','list'])).toContain('finished');
});

test('one shot on the running model without duplicate after restart',async ({},info)=>{
  test.skip(!process.env.BFG_TEST_LLAMA);
  test.setTimeout(110000);
  const {cli}=sandbox(info);
  cli(['trust','--project','.']);
  const at=new Date(Date.now()+3000);
  cli(['schedule','add','--at',at.toISOString(),'Ответь только словом МАЯК, без инструментов и пояснений.'],'y\n');
  await new Promise(resolve=>setTimeout(resolve,Math.max(0,at-Date.now())));
  const answer=cli(['schedule','tick']);
  expect(answer).toContain('МАЯК');
  expect(answer).toContain('done');
  const used=answer.match(/Токенов за запуск (\d+)/);
  expect(used,answer).toBeTruthy();
  expect(Number(used[1])).toBeGreaterThan(0);
  expect(cli(['schedule','history'])).toContain('токенов '+used[1]);
  expect(cli(['schedule','list'])).toContain('токенов '+used[1]);
  expect(cli(['schedule','tick'])).not.toContain('scheduled_at');
  expect(cli(['schedule','history']).match(/done/g)).toHaveLength(1);
  expect(cli(['schedule','list'])).toContain('finished');
});
