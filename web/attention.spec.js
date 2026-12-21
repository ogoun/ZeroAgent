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
