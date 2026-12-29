import {test,expect} from '@playwright/test';
import {mkdirSync,writeFileSync} from 'node:fs';
import {withLocalModel} from './test-model.js';

// Observe what reaches the model before any tool call. This fixture never
// executes a search and does not rely on a live provider or a model decision.
for(const [profile,config,search,fetch] of [
  ['fresh','', 'native',true],
  ['explicit native','[web.search]\nprovider="native"', 'native',true],
  ['explicit DuckDuckGo','[web.search]\nprovider="duckduckgo"', 'duckduckgo',true],
  ['search off','[web.search]\nprovider="off"', null,true],
  ['web off','[web]\nenabled=false', null,false],
]){
  test('first model request exposes web tools according to the profile · '+profile,async({page},info)=>{
    if(config){
      mkdirSync(info.outputPath('profile'),{recursive:true});
      writeFileSync(info.outputPath('profile','config.toml'),config+'\n',{flag:'wx'});
    }
    const prompt='Найди в интернете документацию Python itertools и дай ссылку на неё.';
    const calls=[];
    function reply(messages,res,tools){
      calls.push({messages,tools:tools??[]});
      res.writeHead(200,{'Content-Type':'text/event-stream'});
      for(const [delta,finish_reason] of [[{role:'assistant',content:'Ответ принят'},null],[{},'stop']])
        res.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
      res.end('data: [DONE]\n\n');
    }
    await withLocalModel(page,info,reply,async({ready})=>{
      await page.getByLabel('Задача',{exact:true}).fill(prompt);
      await page.getByLabel('Отправить',{exact:true}).click();
      await expect(page.locator('.feed')).toContainText('Ответ принят');
      await ready();
      expect(calls).toHaveLength(1);
      const {messages,tools}=calls[0];
      expect(JSON.stringify(messages)).toContain(prompt);
      const descriptions=tools.filter(t=>t.function.name==='web_search').map(t=>t.function.description);
      expect(tools.filter(t=>t.function.name==='web_fetch')).toHaveLength(fetch?1:0);
      expect(descriptions).toHaveLength(search?1:0);
      if(search){
        expect(descriptions[0]).toContain('web_fetch');
        expect(descriptions[0]).toContain('DuckDuckGo');
        for(const provider of ['GitHub','Crossref'])
          expect(descriptions[0].includes(provider)).toBe(search==='native');
      }
    },{trusted:null});
  });
}
