import {test, expect} from '@playwright/test';
import {withLocalModel} from './test-model.js';

test('utility registry is project only and preserves a draft without memory',async({page},info)=>{
  let requests=0;
  await withLocalModel(page,info,()=>{requests++},async()=>{
    const field=page.getByLabel('Задача',{exact:true});
    const before=await page.locator('.feed').innerText();
    await field.fill('Мой вопрос');
    await page.keyboard.press('Control+k');
    const commands=page.getByRole('dialog',{name:'Команды'});
    await commands.getByLabel('Поиск команды').fill('утилиты');
    await commands.getByRole('button',{name:/Утилиты/}).click();
    const d=page.getByRole('dialog',{name:'Утилиты проекта'});
    await expect(d).toContainText('разрешите чтение');
    await expect(d.getByRole('button',{name:'Запустить'})).toHaveCount(0);
    await page.keyboard.press('Escape');
    await expect(d).toHaveCount(0);
    await expect(field).toHaveValue('Мой вопрос');
    expect(await page.locator('.feed').innerText()).toBe(before);
    expect(requests).toBe(0);
    await field.fill('');
  });
});

test('registry editor on phone bounds steps and isolates input when switching tools',async({page},info)=>{
  await page.setViewportSize({width:390,height:844});
  await withLocalModel(page,info,()=>{throw Error('no model expected')},async()=>{
    const rows=['tidy-lines','reverse-lines'].map((name,i)=>({
      name,version:'1.0.0',verified:'2026-12-20',pin:String(i).repeat(64),
      description:name+'@1.0.0 · обработка текста',operations:'обработка текста'
    }));
    await page.route('**/api/memory',route=>{
      if(route.request().postDataJSON().action!=='registry')return route.continue();
      return route.fulfill({json:{run:true,publish:true,rows}});
    });
    const d=page.getByRole('dialog',{name:'Утилиты проекта'});
    await page.getByLabel('Меню',{exact:true}).click();
    await page.getByRole('button',{name:'Утилиты',exact:true}).click();
    const create=d.getByRole('button',{name:'Создать утилиту'});
    await create.click();
    const name=d.getByLabel('Имя утилиты');
    await name.fill('tidy-lines');
    const button=label=>d.getByRole('button',{name:label,exact:true});
    const publish=button('Проверить и опубликовать');
    const op=button('Обратить порядок');
    await op.click();
    await expect(publish).toBeDisabled();
    await name.fill('custom');
    await expect(publish).toBeEnabled();
    await expect(publish).toBeInViewport();
    await page.screenshot({path:info.outputPath('recipe390.png')});
    for(let i=1;i<12;i++)await op.click();
    await expect(op).toBeDisabled();
    await button('Убрать последний шаг').click();
    await expect(op).toBeEnabled();
    await page.keyboard.press('Escape');
    await expect(create).toBeVisible();
    const open=button('Ввести строки');
    await open.first().click();
    const field=d.getByLabel('Строки для обработки');
    await field.fill('А'.repeat(17000));
    await expect(button('Запустить')).toBeDisabled();
    await field.fill('Первая строка\nВторая строка');
    await page.keyboard.press('Escape');
    await open.last().click();
    await expect(field).toHaveValue('');
    await page.keyboard.press('Escape');
    await page.keyboard.press('Escape');
    await expect(d).toHaveCount(0);
  });
});
