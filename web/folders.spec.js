import {test,expect} from '@playwright/test';
import {mkdirSync,writeFileSync,utimesSync} from 'node:fs';
import {resolve} from 'node:path';
import {withLocalModel} from './test-model.js';

test('folder keys and sorting keep filtered preview order without reloading the directory',async({page},info)=>{
  let calls=0,loads=0;
  page.on('request',req=>{
    if(req.url().endsWith('/api/workspace')&&req.postDataJSON().action==='list')loads++;
  });
  await withLocalModel(page,info,(_,res)=>{calls++;res.writeHead(500).end()},async({cwd})=>{
    const dir=resolve(cwd,'Книга');
    mkdirSync(resolve(dir,'Рисунки'),{recursive:true});
    const names=['Глава 2.txt','Глава 5.txt','Глава 10.txt'];
    for(const [index,name] of names.entries()){
      const path=resolve(dir,name);
      writeFileSync(path,'x'.repeat([15,3,7][index]));
      const stamp=1700000000+[10,20,0][index];
      utimesSync(path,stamp,stamp);
    }
    await page.setViewportSize({width:1280,height:800});
    await page.keyboard.press('Control+Shift+F');
    const d=page.getByRole('dialog',{name:'Проект',exact:true});
    const tree=d.locator('.fx-tree .fx-name');
    const book=tree.filter({hasText:'Книга'}), art=tree.filter({hasText:'Рисунки'});
    await book.focus();
    await page.keyboard.press('ArrowRight');
    await expect(art).toBeVisible();
    await expect(book).toBeFocused();
    for(const [key,dest] of [['ArrowDown',art],['ArrowUp',book],['ArrowRight',art],['ArrowLeft',book]]){
      await page.keyboard.press(key);
      await expect(dest).toBeFocused();
    }
    await page.keyboard.press('ArrowLeft');
    await expect(art).toHaveCount(0);
    await expect(book).toBeFocused();
    await page.keyboard.press('Enter');
    const filter=d.getByLabel('Найти в папке');
    await filter.fill('Рисун');
    await filter.press('Enter');
    await expect(d.locator('.fx-list')).toContainText('Здесь нет');
    await page.keyboard.press('Alt+ArrowLeft');
    await expect(filter).toHaveValue('Рисун');
    await expect(d.locator('.fx-list .fx-row')).toBeFocused();
    await filter.fill('');
    const sort=d.getByLabel('Сортировка файлов');
    const rows=d.locator('.fx-list .fx-row');
    const order=async(...indices)=>expect.poll(()=>rows.evaluateAll(items=>items.map(b=>b.title))).toEqual(['Рисунки',...indices.map(i=>names[i])]);
    await order(0,1,2);
    const before=loads;
    await sort.selectOption({label:'Сначала новые'});
    await order(1,0,2);
    await sort.selectOption({label:'Сначала старые'});
    await order(2,0,1);
    await sort.selectOption({label:'Сначала мелкие'});
    await order(1,2,0);
    await sort.selectOption({label:'Сначала крупные'});
    await order(0,2,1);
    expect(loads).toBe(before);
    await page.setViewportSize({width:390,height:844});
    await expect(sort).toBeInViewport();
    await sort.selectOption({label:'Сначала новые'});
    await expect(rows.nth(1).locator('.fx-time')).toBeVisible();
    await expect(rows.nth(1).locator('.fx-size')).toBeHidden();
    await page.screenshot({path:info.outputPath('dates390.png')});
    await sort.selectOption({label:'Сначала крупные'});
    await expect(rows.nth(1).locator('.fx-size')).toBeVisible();
    await expect(rows.nth(1).locator('.fx-time')).toBeHidden();
    await page.screenshot({path:info.outputPath('sort390.png')});
    await d.getByLabel('Найти в папке').fill('Глава');
    await rows.first().click();
    await expect(d.locator('.fx-head')).toContainText(names[0]);
    await page.keyboard.press('ArrowRight');
    await expect(d.locator('.fx-head')).toContainText(names[2]);
    await page.keyboard.press('Escape');
    await expect(d.getByLabel('Найти в папке')).toHaveValue('Глава');
    await expect(rows.nth(1)).toHaveAttribute('title',names[2]);
    await expect(rows.nth(1)).toBeFocused();
    await page.keyboard.press('Escape');
    await expect(d).toHaveCount(0);
    expect(calls).toBe(0);
  });
});
