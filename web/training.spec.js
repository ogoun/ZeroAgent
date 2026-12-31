import {test,expect} from '@playwright/test';
import {withLocalModel,assertPinnedClose} from './test-model.js';
import {lessons} from './lessons.js';

for(const [width,height,lang] of [[1280,800,'ru'],[390,720,'ru'],[740,360,'en'],[768,1024,'en']]){
  test('learning mode is inert and localized '+width+' '+lang,async({page},info)=>{
    const calls=[];
    await withLocalModel(page,info,()=>{throw Error('no model request in learning mode')},async({ready})=>{
      if(lang==='en'){
        await page.evaluate(()=>{document.cookie='bfg_appearance_v1=en.dark; Path=/; SameSite=Strict';localStorage.setItem('zero.appearance.v1','en.dark')});
        await page.reload();
        await expect(page.locator('html')).toHaveAttribute('lang','en');
      }
      await page.setViewportSize({width,height});
      const field=page.locator('.composer textarea');
      await field.fill('unsent private draft');
      const menu=page.locator('header .toggle');
      if(await menu.isVisible())await menu.click();
      page.on('request',req=>{
        if(req.method()!=='POST')return;
        const path=new URL(req.url()).pathname;
        if(path.endsWith('/rooms')&&req.postDataJSON().op==='status')return;
        // The app checks for saved drafts and newer builds asynchronously on reload.
        if(path.endsWith('/upgrade')&&['restore','check'].includes(req.postDataJSON().action))return;
        calls.push(path);
      });
      const enter=page.locator('aside .learn-toggle');
      await enter.click();
      const ui=page.locator('dialog.tutorial');
      await expect(ui).toBeVisible();
      await expect(ui).not.toContainText('unsent private draft');
      await expect(ui.locator('input,textarea,form,a[href]')).toHaveCount(0);
      const lesson=ui.locator('.lesson');
      const keys=await ui.locator('nav button').evaluateAll(items=>items.map(x=>x.dataset.guide));
      expect(keys).toContain('threads');
      expect(keys.length).toBe(await page.locator('#app nav').first().locator(':scope>button,:scope>div').count());
      expect(keys.every(key=>Object.hasOwn(lessons,key))).toBe(true);
      for(const [, , ,ids] of Object.values(lessons))for(const id of ids)expect(Object.hasOwn(lessons,id)).toBe(true);
      await ui.locator('[data-guide="/utilities"]').click();
      await lesson.locator('.learn-link').first().click();
      await expect(lesson).toContainText(lang==='ru'?'Имя утилиты':'Utility name');
      await expect(lesson).toContainText('clean-list');
      if(lang==='en')expect(await ui.textContent()).not.toMatch(/[а-яё]/i);
      await assertPinnedClose(lesson,{requireScroll:height<450});
      await page.screenshot({path:info.outputPath('learning-'+width+'.png')});
      await page.keyboard.press('Escape');
      await expect(lesson).not.toBeVisible();
      await expect(ui).toBeVisible();
      if(width===1280){
        for(const key of keys){
          await ui.locator('nav [data-guide="'+key+'"]').click();
          await expect(lesson.locator('p')).not.toBeEmpty();
          await lesson.locator('header button').last().click();
        }
      }
      await ui.locator('.learn-toggle').click();
      await expect(ui).toHaveCount(0);
      await expect(field).toHaveValue('unsent private draft');
      expect(calls.filter(p=>/\/(act|settings|operators|workspace|memory|upgrade|rooms)$/.test(p))).toEqual([]);
      if(await menu.isVisible())await page.keyboard.press('Escape');
      if(lang==='en'){
        await page.evaluate(()=>{document.cookie='bfg_appearance_v1=ru.light; Path=/; SameSite=Strict';localStorage.setItem('zero.appearance.v1','ru.light')});
        await page.reload();
        // Finish restoring the conversation before the fixture sends /exit.
        await ready();
      }
    });
  });
}
