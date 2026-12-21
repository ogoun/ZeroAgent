import {test,expect} from '@playwright/test';
import {writeFileSync,readFileSync,mkdirSync} from 'node:fs';
import {join} from 'node:path';
import {withLocalModel} from './test-model.js';

test('advisor asks before sharing a single question and can be disabled again',async({page},info)=>{
  const question='Which order is stable?';
  const consultations=[],primary=[];
  function answer(res,content){
    res.writeHead(200,{'Content-Type':'text/event-stream'});
    for(const [delta,finish_reason] of [[{role:'assistant',content},null],[{},'stop']])
      res.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
    res.end('data: [DONE]\n\n');
  }
  await withLocalModel(page,info,(messages,response,tools)=>{
    if(messages.length===1&&messages[0].content===question){
      consultations.push({messages,tools});
      return answer(response,'Use input order.');
    }
    const available=!!tools?.some(t=>t.function.name==='ask_advisor');
    if(messages.some(m=>m.role==='tool'))return answer(response,'Проверка завершена');
    primary.push(available);
    if(!available)return answer(response,'Без советника');
    return {index:0,id:'a1',type:'function',function:{name:'ask_advisor',arguments:JSON.stringify({question})}};
  },async({endpointUrl,home,ready})=>{
    mkdirSync(home,{recursive:true});
    const config=join(home,'config.toml');
    const initial='[models]\ndefault="local"\n'+['local','second'].map(id=>
      '[[models.endpoints]]\nid="'+id+'"\nbackend="llama_cpp"\ncontext_tokens=65536\nbase_url="'+endpointUrl+'"\n').join('');
    writeFileSync(config,initial);
    async function set(value){
      await ready();
      const menu=page.getByLabel('Меню',{exact:true});
      if(await menu.isVisible())await menu.click();
      await page.getByRole('button',{name:'Настройки',exact:true}).click();
      const d=page.getByRole('dialog',{name:'Настройки',exact:true});
      await d.getByText('Изменить',{exact:true}).click();
      const select=d.getByLabel('Советник',{exact:true});
      await select.selectOption(value);
      await d.getByRole('button',{name:'Применить',exact:true}).click();
      await expect(d).toHaveCount(0);
      expect(readFileSync(config,'utf8')).toBe(initial);
    }
    async function ask(text){
      await ready();
      await page.getByLabel('Задача',{exact:true}).fill(text);
      await page.getByLabel('Отправить',{exact:true}).click();
    }
    await set('second');
    await ask('Первый закрытый пример');
    const request=page.locator('#request');
    await expect(request).toContainText(question,{timeout:15000});
    await expect(request).toContainText('second · '+new URL(endpointUrl).origin);
    await expect(request).toContainText('[y/N]');
    await expect(page.getByText('Нет (N)',{exact:true})).toBeFocused();
    await expect(page.locator('.feed')).toContainText(question);
    expect(consultations).toHaveLength(0);
    await page.getByText('Нет (N)',{exact:true}).click();
    await expect(page.locator('.feed')).toContainText('Проверка завершена');
    await ready();
    expect(consultations).toHaveLength(0);
    await ask('/new');
    await ask('Ещё один пример');
    await expect(request).toContainText(question,{timeout:15000});
    await expect(request).toContainText('second · '+new URL(endpointUrl).origin);
    await page.getByText('Да (y)',{exact:true}).click();
    await ready();
    expect(consultations).toHaveLength(1);
    expect(consultations[0].messages).toEqual([{role:'user',content:question}]);
    expect(consultations[0].tools??[]).toEqual([]);
    await set('-');
    await ask('/new');
    await ask('Снова без советника');
    await expect(page.locator('.feed')).toContainText('Без советника');
    expect(primary).toEqual([true,true,false]);
    await ready();
  },{script:true});
});
