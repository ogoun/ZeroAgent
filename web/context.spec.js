import {test,expect} from '@playwright/test';
import {withLocalModel} from './test-model.js';

test('context shows a verified diff without sending prompts or tool data to the browser a second time',async({page},info)=>{
  await page.setViewportSize({width:390,height:844});
  const tool={index:0,id:'input',type:'function',function:{name:'ask_user',
    arguments:JSON.stringify({question:'Маркер вопроса 7432'})}};
  await withLocalModel(page,info,()=>tool,async({ready})=>{
    const draft=page.getByLabel('Задача',{exact:true});
    await draft.fill('Маркер задачи 8578');
    await page.getByLabel('Отправить',{exact:true}).click();
    await page.locator('#answer').fill('Маркер ответа 8652');
    await page.getByRole('button',{name:'Ответить',exact:true}).click();
    await ready();
    await draft.fill('Сохранить черновик');
    await page.getByLabel('Меню',{exact:true}).click();
    const pending=page.waitForResponse(r=>r.url().endsWith('/api/settings')).catch(()=>null);
    await page.locator('nav button[title="/inspect"]').click();
    const dialog=page.getByRole('dialog',{name:'Состав контекста'});
    await expect(dialog).toBeVisible();
    const resp=await pending;
    const {id}=resp.request().postDataJSON();
    expect(resp.status()).toBe(200);
    const data=await resp.json();
    expect(JSON.stringify(data)).not.toMatch(/Маркер|8652|7432|8578|ask_user|fixture|localhost|127\.0\.0\.1|[a-f0-9]{64}/i);
    expect(data.turn).toBe(data.previous+1);
    expect(data.bytes).toBeGreaterThan(100);
    expect(data.blocks.find(b=>b.name==='core').changed).toBe(false);
    expect(data.blocks.find(b=>b.name==='dialog').delta).toBeGreaterThan(0);
    await expect(dialog).toContainText('Инструменты');
    await expect(dialog).toContainText('Переписка');
    await expect(dialog).toContainText('Прогноз');
    await expect(dialog).toContainText('Ход '+data.turn);
    expect(await dialog.evaluate(node=>node.scrollWidth<=node.clientWidth)).toBe(true);
    await page.screenshot({path:info.outputPath('context390.png')});
    const post=body=>page.evaluate(async body=>(await fetch('/api/settings',{
      method:'POST',headers:{'X-ZeroAgent':sessionStorage.getItem('zeroagent')},body:JSON.stringify(body)
    })).status,body);
    expect(await post({id:id+1,context:true})).toBe(409);
    expect(await post({id,context:true,raw:true})).toBe(400);
    expect(await post({id,context:false})).toBe(400);
    await page.keyboard.press('Escape');
    await expect(dialog).toHaveCount(0);
    await expect(draft).toHaveValue('Сохранить черновик');
  });
});
