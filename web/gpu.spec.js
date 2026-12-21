import {test,expect} from '@playwright/test';
import {withLocalModel} from './test-model.js';

for(const live of [false,true])test('on-demand GPU information for the whole PC'+(live?' on existing local llama.cpp':''),async({page},info)=>{
  test.skip(live&&!process.env.BFG_TEST_LLAMA,'Needs a running local llama.cpp');
  await withLocalModel(page,info,()=>{throw Error('unexpected inference')},async()=>{
    await page.setViewportSize({width:390,height:844});
    const draft=page.getByLabel('Задача',{exact:true});
    await draft.fill('Черновик');
    const probes=[];
    page.on('request',r=>{
      if(r.url().endsWith('/api/settings')&&r.postDataJSON()?.gpu)probes.push(r.postDataJSON());
    });
    await page.getByTitle('Выбрать модель',{exact:true}).click();
    const dialog=page.getByRole('dialog',{name:'Выбор модели'});
    const check=dialog.getByRole('button',{name:'Проверить llama.cpp'});
    await expect(check).toBeVisible();
    expect(probes).toHaveLength(0);
    const response=page.waitForResponse(r=>r.url().endsWith('/api/settings')&&r.request().postDataJSON().port);
    await check.click();
    const data=await (await response).json();
    expect(probes).toHaveLength(1);
    expect(data.note).toMatch(/^llama\.cpp отвечает/);
    expect(Object.keys(data).sort()).toEqual(['gpu','note']);
    for(const c of data.gpu||[]){
      expect(Object.keys(c).sort()).toEqual(['free','index','load','temp','total','used']);
      expect(c.total).toBeGreaterThan(0);
      if(c.load!=null)expect(c.load).toBeLessThanOrEqual(100);
      if(c.free!=null)expect(c.free).toBeLessThanOrEqual(c.total);
    }
    await expect(dialog).toContainText('Видеокарты этого ПК');
    if(data.gpu?.length)await expect(dialog).toContainText('МиБ');
    else await expect(dialog).toContainText('нет данных');
    if(live)console.log('device sample',JSON.stringify(data.gpu));
    await page.screenshot({path:info.outputPath('profileGpu390.png')});
    if(!live){
      const samples=[null,[{index:1,total:4000,used:3000,free:null,load:null},{index:2,total:8192,free:0,load:0}]];
      await page.route('**/api/settings',r=>r.fulfill({json:{note:data.note,gpu:samples.pop()}}));
      await check.click();
      await expect(dialog).toContainText('GPU 1 · загрузка неизвестна · свободно 1000 из 4000 МиБ');
      await expect(dialog).toContainText('GPU 2 · загрузка 0 % · свободно 0 из 8192 МиБ');
      expect(await dialog.evaluate(el=>el.scrollWidth<=el.clientWidth)).toBe(true);
      await check.click();
      await expect(dialog).toContainText('нет данных');
      await expect(dialog).not.toContainText('МиБ');
    }
    await page.keyboard.press('Escape');
    await expect(draft).toHaveValue('Черновик');
    await draft.clear();
  },{live});
});
