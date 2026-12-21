import {test,expect} from '@playwright/test';
import {withLocalModel} from './test-model.js';
import {existsSync,readdirSync,readFileSync} from 'node:fs';
import {join} from 'node:path';

test('private templates fill a draft, survive restart and remain scoped to one project',async({page},info)=>{
  test.setTimeout(80000);
  const title='Проверка кода',snippet='Проверь {{папка}}.\nСоставь таблицу для {{папка}} на {{язык}}.';
  const params='модуль <script>1</script>';
  const errors=[];
  let calls=0,request;
  page.on('pageerror',err=>errors.push(err.message));
  page.on('request',req=>{
    if(req.url().endsWith('/api/templates'))request=req.postDataJSON();
  });
  const reply=(_,res)=>{calls++;res.end()};
  const button=name=>page.getByRole('button',{name,exact:true});
  const dialog=page.getByRole('dialog',{name:'Шаблоны задач'});
  const list=dialog.getByLabel('Мои шаблоны'),name=dialog.getByLabel('Название',{exact:true});
  const text=dialog.getByLabel('Текст задачи'),status=dialog.getByRole('status');
  const draft=page.getByLabel('Задача',{exact:true});
  const open=async()=>{
    const menu=page.getByLabel('Меню',{exact:true});
    if(await menu.isVisible())await menu.click();
    await button('Настройки').click();
    await button('Шаблоны задач').click();
    await expect(list).toBeEnabled();
  };
  const cancel=async()=>{
    await button('Закрыть шаблоны').click();
    await button('Закрыть настройки').click();
  };
  const direct=body=>page.evaluate(async body=>(await fetch('/api/templates',{
    method:'POST',headers:{'X-ZeroAgent':sessionStorage.getItem('zeroagent')},body:JSON.stringify(body)
  })).status,body);
  await withLocalModel(page,info,reply,async({home})=>{
    const dir=join(home,'projects',readdirSync(join(home,'projects'))[0]);
    const file=join(dir,'ui-templates.json');
    await draft.fill('Сначала изучи проект.');
    await open();
    await expect(list.locator('option')).toHaveCount(1);
    expect(existsSync(file)).toBe(false);
    await name.fill(title);
    await text.fill(snippet);
    await button('Сохранить').click();
    await expect(status).toHaveText('Шаблон сохранён.');
    const {id,rev}=request;
    expect(await direct({id,action:'save',rev,name:title,text:'устарело'})).toBe(409);
    expect(await direct({id:id+1,action:'list'})).toBe(409);
    await button('Вставить в задачу').click();
    await expect(status).toContainText('папка');
    await dialog.getByLabel('папка',{exact:true}).fill(params);
    await dialog.getByLabel('язык',{exact:true}).fill('русском');
    await button('Вставить в задачу').click();
    await expect(draft).toHaveValue('Сначала изучи проект.\nПроверь '+params+'.\nСоставь таблицу для '+params+' на русском.');
    await expect(button('Отправить')).toBeEnabled();
    expect(JSON.parse(readFileSync(file,'utf8'))).toEqual({[title]:snippet});
    await page.reload();
    await expect(page.locator('.badge')).toHaveText('Готов к работе');
    await open();
    await list.selectOption(title);
    await expect(text).toHaveValue(snippet);
    await expect(dialog.getByLabel('папка',{exact:true})).toHaveValue('');
    await text.fill('  /exit');
    await button('Сохранить').click();
    await expect(status).toContainText('без команд');
    await text.fill('{{действие}}');
    await dialog.getByLabel('действие',{exact:true}).fill('/exit');
    await button('Вставить в задачу').click();
    await expect(status).toContainText('без команд');
    await text.fill('Перечисли риски.');
    await button('Сохранить').click();
    await expect(status).toContainText('[y/N]');
    await page.keyboard.press('Enter');
    expect(JSON.parse(readFileSync(file,'utf8'))).toEqual({[title]:snippet});
    await button('Сохранить').click();
    await page.keyboard.press('y');
    await expect(status).toHaveText('Шаблон сохранён.');
    await cancel();
  });
  await page.setViewportSize({width:390,height:780});
  await withLocalModel(page,info,reply,async()=>{
    await open();
    await expect(list.locator('option')).toHaveCount(1);
    await cancel();
  },{cwd:info.outputPath('other')});
  await withLocalModel(page,info,reply,async()=>{
    await open();
    await list.selectOption(title);
    await expect(text).toHaveValue('Перечисли риски.');
    expect(await dialog.evaluate(el=>el.scrollWidth<=el.clientWidth+1)).toBe(true);
    await dialog.screenshot({path:info.outputPath('templates.png')});
    await button('Удалить').click();
    await button('Нет (N)').click();
    await expect(list.locator('option')).toHaveCount(2);
    await button('Удалить').click();
    await button('Да (y)').click();
    await expect(status).toHaveText('Шаблон удалён.');
    await expect(list.locator('option')).toHaveCount(1);
    await cancel();
  },{trusted:true});
  expect(errors).toEqual([]);
  expect(calls).toBe(0);
});
