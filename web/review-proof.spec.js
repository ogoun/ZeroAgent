import {test, expect} from '@playwright/test';
import {writeFileSync, readdirSync} from 'node:fs';
import {resolve} from 'node:path';
import {DatabaseSync} from 'node:sqlite';
import {execFileSync} from 'node:child_process';
import {withLocalModel} from './test-model.js';

for(const [scenario,paths,evidence,wanted] of [
  ['exact line',['a.txt'],['const limit = 10;'],[1]],
  ['partial and invented',['a.txt'],['const limit = 1','const limit = 100;','const limit = 10;'],[3]],
  ['same line in two files',['a.txt','b.txt'],['const limit = 10;'],[]],
  ['same read twice',['a.txt','a.txt'],['const limit = 10;'],[1]],
  ['comma inside quote',['a.txt'],['missing, const limit = 10;','const limit = 10;'],[2]],
  ['no read',[],['const limit = 10;'],[]],
  ['formatted output',['a.txt'],['     2\tconst limit = 10;'],[]]
]){
  test('review verifies '+scenario+' against this reviewer journal',async({page},info)=>{
    let index=0,request;
    const tool=(name,args)=>({index:0,id:'case'+index,type:'function',
      function:{name,arguments:JSON.stringify(args)}});
    await withLocalModel(page,info,(messages,response)=>{
      if(index<paths.length)return tool('read',{path:paths[index++]});
      if(index++===paths.length)return tool('finish',{status:'done',result:'peer-result',
        evidence,open_issues:[]});
      request=messages;
      response.writeHead(200,{'Content-Type':'text/event-stream'});
      for(const [delta,finish_reason] of [[{role:'assistant',content:'Ответ готов.'},null],[{},'stop']])
        response.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
      response.end('data: [DONE]\n\n');
    },async({cwd,home,ready})=>{
      for(const path of ['a.txt','b.txt'])writeFileSync(resolve(cwd,path),'// test\nconst limit = 10;\n');
      await page.getByLabel('Задача',{exact:true}).fill('/review Check a.txt and b.txt');
      await page.getByLabel('Отправить',{exact:true}).click();
      await expect(page.locator('.feed')).toContainText('Ответ готов.');
      await ready();
      const text=request.filter(m=>m.role==='user').map(m=>m.content).join('\n');
      expect(text).toContain('peer-result');
      expect(text).toContain('Verify conclusions and unmatched evidence independently.');
      const progress=(...flags)=>execFileSync(process.env.BFG_TEST_BIN || 'bfg',
        ['progress','--project',cwd,'--limit','1',...flags],
        {cwd,env:{...process.env,ZA_HOME:home},windowsHide:true,encoding:'utf8',timeout:15000});
      const raw=progress('--json');
      expect(JSON.parse(raw).agents[0].review.evidence).toEqual({reports:1,
        reports_with_matches:Number(wanted.length>0),cited:evidence.length,matched:wanted.length});
      expect(raw).not.toContain('peer-result');
      expect(raw).not.toContain('const limit');
      const display=progress();
      expect(display).toContain('дословных цитат '+wanted.length+' из '+evidence.length);
      expect(display).not.toContain('peer-result');
      const folder=resolve(home,'projects');
      const db=new DatabaseSync(resolve(folder,readdirSync(folder)[0],'journal.db'),{readOnly:true});
      try{
        const rows=db.prepare("SELECT payload FROM events WHERE kind='effect.receipt' ORDER BY seq").all()
          .map(r=>JSON.parse(r.payload).result?.value).filter(r=>r?.peer?.kind==='finding');
        expect(rows).toHaveLength(1);
        const [{peer,review_checks}]=rows;
        expect(peer.tainted).toBe(true);
        expect(review_checks).toHaveLength(1);
        const [check]=review_checks;
        expect(check.finding).toBe(peer.seq);
        expect(check.report.evidence).toEqual(evidence);
        expect(text).toContain('"evidence":'+JSON.stringify(evidence));
        expect(check.exact_read_lines.map(x=>x.evidence)).toEqual(wanted);
        expect(text).toContain('"exact_read_lines":'+JSON.stringify(check.exact_read_lines,
          ['evidence','line','receipt']));
        for(const hit of check.exact_read_lines){
          expect(hit.line).toBe(2);
          const found=db.prepare("SELECT e.payload FROM events e JOIN bus_messages m ON e.run_id=m.from_run "+
            "WHERE e.seq=? AND e.kind='effect.receipt' AND m.seq=? AND e.seq<m.seq").get(hit.receipt,peer.seq);
          expect(JSON.parse(found.payload).result.value.content).toContain('     2\tconst limit = 10;\n');
        }
      }finally{db.close();}
    },{script:true});
  });
}
