import {test,expect} from '@playwright/test';
import {DatabaseSync} from 'node:sqlite';
import {readdirSync} from 'node:fs';
import {resolve} from 'node:path';
import {withLocalModel} from './test-model.js';

test('time of the model and memory remain separate after reload',async({page},info)=>{
  let requests=0;
  await withLocalModel(page,info,(_,response)=>{requests++;response.writeHead(500).end();},
  async({ready,home})=>{
    await page.setViewportSize({width:390,height:844});
    const folder=resolve(home,'projects');
    const db=new DatabaseSync(resolve(folder,readdirSync(folder)[0],'journal.db'));
    try{
      const ts='2026-01-02T03:04:05Z';
      db.prepare("INSERT INTO runs(id,project_id,root_id,role,status,created_at,updated_at) VALUES(zeroblob(16),'sample',zeroblob(16),'top','done',?,?)").run(ts,ts);
      const event=db.prepare("INSERT INTO events(id,run_id,ts,actor,kind,schema_v,payload,tainted) VALUES(randomblob(16),zeroblob(16),?,?,?,1,?,0)");
      const usage=db.prepare("INSERT INTO usage(run_id,seq,model,input,cached,output,reasoning,ts) VALUES(zeroblob(16),?,'private-profile',10,7,3,0,?)");
      event.run(ts,'runtime','memory.recall',JSON.stringify({event:'prompt',state:'hits',tokens:31,ms:17}));
      for(const delta of [{duration_ms:107,ttft_ms:19},{duration_ms:52,kind:'compact'},{duration_ms:-1}]){
        const body={endpoint:'private-profile',usage:{input:10,cached:7,output:3,reasoning:0},...delta};
        const {lastInsertRowid}=event.run(ts,'model','model.usage',JSON.stringify(body));
        usage.run(lastInsertRowid,ts);
      }
      await page.getByRole('button',{name:'Меню',exact:true}).click();
      await page.getByRole('button',{name:'Расход памяти',exact:true}).click();
      await expect(page.locator('.accepted').last()).toHaveText('/cost memory');
      await ready();
      for(const reload of [false,true]){
        if(reload){await page.reload();await ready();}
        const feed=page.locator('.feed');
        for(const s of ['Время модели · измерено 2 из 3 · сумма 159 мс','до первого токена в среднем 19 мс',
          'на сжатие 52 мс','Подсказки памяти · измерено 1 из 1','оценка 31 ток. · сумма времени 17 мс'])
          await expect(feed).toContainText(s);
        await expect(feed).not.toContainText('private-profile');
        expect(await page.evaluate(()=>document.documentElement.scrollWidth)).toBe(390);
      }
      expect(requests).toBe(0);
    }finally{db.close();}
  });
});
