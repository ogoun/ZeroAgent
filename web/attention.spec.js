import {test, expect} from '@playwright/test';
import {withLocalModel} from './test-model.js';

for(const colorScheme of ['light','dark'])test('prompt focus stays visible over a long request · '+colorScheme,async({page},info)=>{
  await page.emulateMedia({colorScheme,reducedMotion:'reduce'});
  const question='Какие разделы включить в сборник? '+('Предисловие, введение и указатель. '.repeat(16));
  const options=['Все разделы','Только введение'];
  const tool={index:0,id:'prompt',type:'function',function:{name:'ask_user',arguments:JSON.stringify({question,options})}};
  await withLocalModel(page,info,()=>tool,async({ready})=>{
    await page.setViewportSize({width:390,height:720});
    await page.getByLabel('Задача',{exact:true}).fill('Уточни состав сборника.');
    await page.getByLabel('Отправить',{exact:true}).click();
    const card=page.locator('.answer');
    const text=card.getByRole('textbox');
    await expect(text).toBeFocused();
    await expect(card).toHaveCSS('display','flex');
    const body=card.locator('.request');
    await expect(body).toContainText('Какие разделы включить');
    expect(await body.evaluate(el=>el.scrollHeight>el.clientHeight)).toBe(true);
    await body.evaluate(el=>el.scrollTop=el.scrollHeight);
    await expect(card.getByRole('alert')).toBeInViewport({ratio:1});
    await expect(card.getByRole('button',{name:'Ответить'})).toBeInViewport({ratio:1});
    await expect(text).toBeInViewport({ratio:1});
    await expect(text).toHaveCSS('outline-style','solid');
    expect(await card.evaluate(el=>el.scrollWidth===el.clientWidth)).toBe(true);
    await card.screenshot({path:info.outputPath('prompt-'+colorScheme+'.png')});
    await text.fill('Только введение');
    await text.press('Enter');
    await ready();
    await expect(page).toHaveTitle('ZeroAgent');
  });
});

test('an incoming approval leaves the draft and caret intact until an explicit decision',async({page},info)=>{
  let respond;
  await withLocalModel(page,info,(messages,res)=>{
    respond=()=>{
      const tool={index:0,id:'edit',type:'function',function:{name:'bash',arguments:JSON.stringify({cmd:'echo test'})}};
      res.writeHead(200,{'Content-Type':'text/event-stream'});
      for(const [delta,finish_reason] of [[{role:'assistant',content:null},null],[{tool_calls:[tool]},null],[{},'tool_calls']])
        res.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
      res.end('data: [DONE]\n\n');
    };
  },async({ready})=>{
    await page.getByLabel('Режим работы').selectOption('ask');
    await expect(page.getByLabel('Режим работы')).toHaveValue('ask');
    const draft=page.getByLabel('Задача',{exact:true});
    await draft.fill('Проверь команду');
    await page.getByLabel('Отправить',{exact:true}).click();
    await expect.poll(()=>!!respond).toBe(true);
    await draft.fill('только чтение');
    await draft.evaluate(el=>el.setSelectionRange(6,6));
    respond();
    const card=page.locator('.answer');
    await expect(card).toContainText('Требуется подтверждение');
    await expect(draft).toBeFocused();
    await page.keyboard.press('Space');
    await page.keyboard.type('x');
    await page.keyboard.press('Escape');
    await page.keyboard.press('Enter');
    await expect(draft).toHaveValue('только x\n чтение');
    await expect(card).toBeVisible();
    const reason=card.getByLabel('Причина отказа');
    await reason.fill('позже');
    await reason.press('Enter');
    await expect(card).toBeVisible();
    await card.getByRole('button',{name:'Нет (N)'}).click();
    await ready();
    await expect(draft).toHaveValue('только x\n чтение');
  });
});
