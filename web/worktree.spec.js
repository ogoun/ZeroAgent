import {test, expect} from '@playwright/test';
import {writeFileSync,readFileSync,readdirSync,existsSync,mkdirSync} from 'node:fs';
import {resolve} from 'node:path';
import {DatabaseSync} from 'node:sqlite';
import {execFileSync} from 'node:child_process';
import {withLocalModel} from './test-model.js';

for(const fault of ['none','whitespace','json','markers']){
  test('worktree checks the candidate before writing '+fault,async({page},info)=>{
    const cwd=info.outputPath('workspace');
    mkdirSync(cwd,{recursive:true});
    const env=Object.fromEntries(Object.entries(process.env).filter(([k])=>!/^GIT_/i.test(k)));
    env.GIT_CONFIG_NOSYSTEM='1';
    env.GIT_CONFIG_GLOBAL=process.platform==='win32'?'NUL':'/dev/null';
    const git=(...args)=>execFileSync('git',['-c','core.hooksPath=','-c','core.autocrlf=false',...args],
      {cwd,env,windowsHide:true,encoding:'utf8',timeout:10000});
    git('init','--quiet','--template=');
    const files=[fault==='markers'?'a.txt':'a.json','sub/b.txt'];
    mkdirSync(resolve(cwd,'sub'));
    const read=path=>readFileSync(resolve(cwd,path),'utf8');
    const original='{"key":"original"}\n';
    for(const path of files)writeFileSync(resolve(cwd,path),original);
    git('add','--',...files);
    const index=readFileSync(resolve(cwd,'.git/index'));
    const head=read('.git/HEAD');
    let next=0,unmodified,refused=false,firstIntegrated=false,compactions=0;
    const steps=[];
    for(const path of files){
      steps.push(['read',{path}]);
      if(path===files[0]&&fault!=='none'){
        const candidate=fault==='json'?'broken':fault==='markers'?'<<<<<<< mine\nconflict':original.trimEnd()+'   ';
        steps.push(['edit',{path,old:original.trimEnd(),new:candidate}]);
      }
      steps.push(['edit',{path,old:'original',new:'replaced'}],['read',{path}]);
      if(path===files[0]&&fault==='none')steps.push(['glob',{pattern:'*.json'}]);
      steps.push(['finish',{status:'done',result:'peer-result',evidence:['replaced'],open_issues:[]}]);
    }
    await withLocalModel(page,info,(messages,response)=>{
      if(String(messages.at(-1)?.content).includes('action="compact"')){
        compactions++;
        response.writeHead(200,{'Content-Type':'text/event-stream'});
        const content='## Decisions\nCheck first file\n## Files changed\n-\n## Errors\n-\n## Next step\nVerify work';
        for(const [delta,finish_reason] of [[{role:'assistant',content},null],[{},'stop']])
          response.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
        return void response.end('data: [DONE]\n\n');
      }
      if(next===2 && fault!=='none'){
        unmodified=read(files[0])===original;
        refused=JSON.stringify(messages.at(-1)).includes(fault==='json'?'invalid JSON':'Git check failed');
      }
      const step=steps[next++];
      if(!step){
        response.writeHead(200,{'Content-Type':'text/event-stream'});
        for(const [delta,finish_reason] of [[{role:'assistant',content:'Ответ готов.'},null],[{},'stop']])
          response.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
        return void response.end('data: [DONE]\n\n');
      }
      const [name,args]=step;
      if(name==='read'&&args.path===files[1]&&!firstIntegrated){
        firstIntegrated=read(files[0])===original.replace('original','replaced')&&read(files[1])===original;
      }
      const call={index:0,id:'edit'+next,type:'function',function:{name,arguments:JSON.stringify(args)}};
      if(fault==='none'&&(next===3||next===4)){
        response.writeHead(200,{'Content-Type':'text/event-stream'});
        const usage={prompt_tokens:25500,completion_tokens:12,total_tokens:25512};
        for(const [delta,finish_reason] of [[{role:'assistant',content:null},null],[{tool_calls:[call]},null],[{},'tool_calls']])
          response.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}],usage:finish_reason?usage:null})+'\n\n');
        return void response.end('data: [DONE]\n\n');
      }
      return call;
    },async({home,ready})=>{
      await page.getByLabel('Задача',{exact:true}).fill('/work '+files.join(' | ')+' | Replace original with replaced in each file');
      await page.getByLabel('Отправить',{exact:true}).click();
      await expect(page.locator('.feed')).toContainText('Ответ готов.',{timeout:45000});
      await ready();
      const folder=resolve(home,'projects');
      const db=new DatabaseSync(resolve(folder,readdirSync(folder)[0],'journal.db'),{readOnly:true});
      try{
        const row=db.prepare("SELECT payload FROM events WHERE kind='work.measured'").get();
        expect(JSON.parse(row.payload)).toMatchObject({worktree_checks:2,completed:2});
        if(fault==='none'){
          expect(compactions).toBe(2);
          const reads=db.prepare("SELECT e.seq FROM events e JOIN runs r ON r.id=e.run_id WHERE e.kind='context.compacted' AND r.role='worker' ORDER BY e.seq").all();
          expect(reads).toHaveLength(2);
          await page.setViewportSize({width:390,height:844});
          await page.reload();
          await ready();
          const brief=page.locator('article.brief details').last();
          if(!await brief.evaluate(node=>node.open))await brief.locator('summary').click();
          await brief.getByRole('button',{name:'Детали задачи'}).click();
          await page.getByRole('dialog',{name:'Детали задачи'}).getByRole('button',{name:'Ход работы'}).click();
          const dialog=page.getByRole('dialog',{name:'Ход работы'});
          const evidence=db.prepare("SELECT payload FROM events WHERE kind='work.changed' AND json_type(payload,'$.result')='object' ORDER BY seq").all();
          expect(evidence).toHaveLength(2);
          for(const [i,r] of evidence.entries()){
            const {path,read_receipt}=JSON.parse(r.payload).result;
            expect(read_receipt).toBeGreaterThan(0);
            if(i===0)expect(read_receipt).toBeLessThan(reads[0].seq);
            expect(path).toBe(files[i]);
            await expect(dialog).toContainText('Файл №'+(i+1)+' · изменён, итоговая версия прочитана · чтение #'+read_receipt);
            await expect(dialog).not.toContainText(path);
          }
          expect(await dialog.evaluate(el=>el.scrollWidth<=el.clientWidth)).toBe(true);
          await page.keyboard.press('Escape');
          await expect(dialog).toHaveCount(0);
          await page.keyboard.press('Escape');
          await expect(page.getByRole('dialog',{name:'Детали задачи'})).toHaveCount(0);
        }
      }finally{db.close();}
      if(fault!=='none'){expect(unmodified).toBe(true);expect(refused).toBe(true);}
      expect(firstIntegrated).toBe(true);
      for(const path of files)expect(read(path)).toBe(original.replace('original','replaced'));
      expect(readFileSync(resolve(cwd,'.git/index')).equals(index)).toBe(true);
      expect(read('.git/HEAD')).toBe(head);
      expect(existsSync(resolve(cwd,'.git/worktrees'))).toBe(false);
      expect(readdirSync(resolve(cwd,'.zero-agent/work/worktrees'))).toEqual([]);
    },{script:true});
  });
}
