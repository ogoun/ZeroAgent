import {test, expect} from '@playwright/test';
import {withLocalModel} from './test-model.js';

test('filter checkpoints and open just the matched path with Enter or arrows',async({page},info)=>{
  let calls=0;
  await withLocalModel(page,info,()=>{throw Error('unexpected model request')},async()=>{
    await page.setViewportSize({width:390,height:820});
    const paths=[];
    await page.route('**/api/workspace',route=>{
      const {action,path}=route.request().postDataJSON();
      if(action==='checkpoints')return route.fulfill({json:{points:[
        {kind:'files',id:'1-1',note:{files:['other.txt','docs/ReadMe.md']}},
        {kind:'files',id:'1-2',note:{files:['readme.txt']}},
        {kind:'files',id:'1-3',note:{files:[]}}
      ]}});
      if(action==='compare'){
        paths.push(path);
        return route.fulfill({json:{unavailable:true}});
      }
      if(action==='save')calls++;
      return route.continue();
    });
    const field=page.getByLabel('Задача',{exact:true});
    await field.fill('Сохранить черновик');
    const before=await page.locator('.feed').innerText();
    await page.keyboard.press('Control+Shift+F');
    const dialog=page.getByRole('dialog',{name:'Проект',exact:true});
    await dialog.getByRole('button',{name:'Контрольные точки',exact:true}).click();
    const search=dialog.getByLabel('Найти по файлу, номеру или коммиту');
    await search.fill('READme');
    const first=dialog.getByRole('button',{name:'Сравнить docs/ReadMe.md'});
    const second=dialog.getByRole('button',{name:'Сравнить readme.txt'});
    await search.press('ArrowDown');
    await expect(first).toBeFocused();
    await page.keyboard.press('ArrowDown');
    await expect(second).toBeFocused();
    await page.keyboard.press('ArrowUp');
    await expect(first).toBeFocused();
    await page.keyboard.press('ArrowUp');
    await expect(search).toBeFocused();
    await search.press('Enter');
    const box=page.getByRole('dialog',{name:'Сравнение со снимком'});
    await expect(box).toContainText('Нет доступной пары');
    expect(paths).toEqual(['docs/ReadMe.md']);
    await page.keyboard.press('Escape');
    await expect(first).toBeFocused();
    await expect(search).toHaveValue('READme');
    await search.fill('1-3');
    await search.press('Enter');
    await expect(box).toHaveCount(0);
    await expect(search).toBeFocused();
    await page.keyboard.press('Escape');
    await expect(dialog).toHaveCount(0);
    await expect(field).toHaveValue('Сохранить черновик');
    expect(await page.locator('.feed').innerText()).toBe(before);
    expect(calls).toBe(0);
    await field.fill('');
  });
});
