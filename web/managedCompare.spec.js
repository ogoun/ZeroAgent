import {test, expect} from '@playwright/test';
import {readFileSync, writeFileSync, renameSync} from 'node:fs';
import {join} from 'node:path';
import {withLocalModel} from './test-model.js';

const offline=()=>{throw Error('unexpected model request')};
async function settings(page) {
  const menu=page.getByLabel('Меню',{exact:true});
  if(await menu.isVisible())await menu.click();
  await page.getByRole('button',{name:'Настройки',exact:true}).click();
  const dlg=page.getByRole('dialog',{name:'Настройки',exact:true});
  await expect(dlg).toBeVisible();
  return dlg;
}
async function packs(page) {
  await (await settings(page)).getByRole('button',{name:'Установить навык'}).click();
}
const pick=page=>page.getByRole('button',{name:/Документы · docs-office/});
const yes=page=>page.getByRole('button',{name:'Да (y)',exact:true});

test('file comparison covers only the packaged paths while trust is current',async({page},info)=>{
  test.setTimeout(65000);
  const home=info.outputPath('profile'),cwd=info.outputPath('workspace');
  const marker='private-description-should-not-be-sent';
  await page.setViewportSize({width:390,height:780});
  await withLocalModel(page,info,offline,async({ready})=>{
    const open=async()=>{
      const dlg=await settings(page);
      await dlg.getByText('Навыки и MCP',{exact:true}).click();
      const pending=page.waitForResponse(r=>r.url().endsWith('/api/settings'));
      await dlg.getByRole('button',{name:'Показать состав'}).click();
      const payload=await (await pending).text();
      expect(payload).not.toContain(marker);
      await expect.poll(()=>dlg.evaluate(el=>el.scrollWidth-el.clientWidth)).toBe(0);
      return dlg;
    };
    await packs(page);
    await pick(page).click();
    await yes(page).click();
    await ready();
    let dlg=await open();
    await expect(dlg).not.toContainText('Сравнение папки');
    const grant=async()=>{
      await dlg.getByRole('button',{name:'Доверие',exact:true}).click();
      await yes(page).click();
      await ready();
    };
    await grant();
    dlg=await open();
    await expect(dlg).toContainText('Совпадает с поставкой');
    await page.keyboard.press('Escape');
    const folder=join(cwd,'.zero-agent','skills','docs-office');
    const skill=join(folder,'SKILL.md');
    const original=readFileSync(skill,'utf8');
    const edited=original.replace('---',marker+'<b>проверка</b>');
    expect(edited).not.toBe(original);
    writeFileSync(skill,edited);
    writeFileSync(join(folder,'extra.txt'),marker);
    dlg=await open();
    await grant();
    dlg=await open();
    await expect(dlg).toContainText('Изменено 1 · отсутствует 0 · добавлено 1');
    await page.keyboard.press('Escape');
    const picker=page.getByRole('dialog',{name:'Навыки и MCP',exact:true});
    const diff=picker.getByText('Сравнить файлы',{exact:true});
    const showDiff=async()=>{
      await page.getByLabel('Меню',{exact:true}).click();
      const request=page.waitForResponse(r=>r.url().endsWith('/api/settings')&&r.request().postDataJSON().page===0);
      await page.locator('nav button[title="/skills"]').click();
      const raw=await (await request).text();
      for(const value of [home,cwd,'extra.txt','private-copy',marker])expect(raw).not.toContain(value);
      await expect(picker).not.toContainText('Читаем список');
    };
    await showDiff();
    await diff.click();
    await expect(picker).toContainText('SKILL.md · изменён');
    await expect(picker).toContainText('scripts/office.py · совпадает');
    await expect(picker).toContainText('skills.lock · совпадает');
    const row=picker.getByText('SKILL.md · изменён',{exact:true});
    const preview=picker.locator('pre');
    await expect(picker).not.toContainText(marker);
    const api=page.waitForRequest(r=>r.url().endsWith('/api/settings')&&r.postDataJSON().packDiff);
    await row.click();
    const req=await api;
    await expect(preview).toContainText('− 1  ---',{useInnerText:true});
    await expect(preview).toContainText('+ 1  '+marker+'<b>проверка</b>');
    await expect(preview.locator('b')).toHaveCount(0);
    expect(await preview.textContent()).not.toContain(original.split('\n')[2].trim());
    await page.screenshot({path:info.outputPath('packlines390.png')});
    expect(await picker.evaluate(el=>el.scrollWidth<=el.clientWidth)).toBe(true);
    const again=async packDiff=>page.evaluate(async({body,url,headers})=>{
      const res=await fetch(url,{headers,method:'POST',body:JSON.stringify(body)});
      return [res.status,await res.text()];
    },{body:{...req.postDataJSON(),packDiff},url:req.url(),headers:req.headers()});
    const ref=req.postDataJSON().packDiff;
    for(const invalid of [['../docs-office',ref[1]],['docs-office',98],['docs-office','extra.txt']]){
      const [code,body]=await again(invalid);
      expect(code).toBeGreaterThanOrEqual(400);
      expect(body).not.toContain(marker);
    }
    await row.click();
    await expect(preview).toHaveCount(0);
    writeFileSync(skill,edited+'\nчерновик');
    await row.click();
    await expect(picker).toContainText('Сравнение недоступно');
    await expect(picker).not.toContainText(marker);
    await page.keyboard.press('Escape');
    renameSync(join(folder,'scripts','office.py'),join(folder,'private-copy'));
    await showDiff();
    await expect(diff).toHaveCount(0);
    await page.keyboard.press('Escape');
    dlg=await open();
    await grant();
    await showDiff();
    await diff.click();
    await expect(picker).toContainText('scripts/office.py · отсутствует');
    await expect(picker).toContainText('добавлено 2');
    await page.screenshot({path:info.outputPath('packdiff390.png')});
    await page.keyboard.press('Escape');
    expect(readFileSync(skill,'utf8')).toBe(edited+'\nчерновик');
    writeFileSync(skill,edited+'\n-----BEGIN '+'PRIVATE KEY-----\n');
    dlg=await open();
    await grant();
    await showDiff();
    await diff.click();
    await row.click();
    await expect(picker).toContainText('Сравнение недоступно');
    await expect(picker).not.toContainText(marker);
    await page.keyboard.press('Escape');
  });
});
