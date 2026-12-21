import {test, expect} from '@playwright/test';
import {readFileSync, writeFileSync, readdirSync, existsSync, mkdirSync} from 'node:fs';
import {createHash} from 'node:crypto';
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

// An earlier bundle, simulated without introducing a second agent binary.
function earlier(dir){
  const files=['SKILL.md','requirements.txt','scripts/artifact.py','scripts/ocr.ps1','scripts/office.py','scripts/speech.ps1'];
  const skill=join(dir,files[0]);
  const before=readFileSync(skill,'utf8')+'\nАрхивная версия\n';
  writeFileSync(skill,before);
  const sum=createHash('sha256');
  for(const file of files)for(const bytes of [Buffer.from(file),readFileSync(join(dir,file))]){
    const len=Buffer.alloc(8);len.writeBigUInt64BE(BigInt(bytes.length));sum.update(len);sum.update(bytes);
  }
  const lock=join(dir,'skills.lock');
  const meta=JSON.parse(readFileSync(lock,'utf8'));
  meta.release='0.0.0';meta.tree_sha256=sum.digest('hex');
  writeFileSync(lock,JSON.stringify(meta));
  return before;
}

test('update from bundled files checks trust twice, keeps the old package and refuses local edits',async({page},info)=>{
  test.setTimeout(80000);
  await page.setViewportSize({width:390,height:780});
  await withLocalModel(page,info,offline,async({cwd,ready})=>{
    const za=join(cwd,'.zero-agent'),dir=join(za,'skills','docs-office');
    const backups=join(za,'skill-backups');
    const skill=join(dir,'SKILL.md');
    const grant=async()=>{
      await (await settings(page)).getByRole('button',{name:'Доверие',exact:true}).click();
      await yes(page).click();
      await ready();
    };
    const dialog=page.getByRole('dialog',{name:'Навыки и MCP',exact:true});
    const update=dialog.getByRole('button',{name:'Обновить docs-office'});
    const open=async()=>{
      await page.getByLabel('Меню',{exact:true}).click();
      await page.locator('nav button[title="/skills"]').click();
      await expect(dialog.getByText('Сравнить файлы')).toBeVisible();
    };
    const begin=async()=>{
      await open();
      await update.click();
      await expect(page.getByText('Обновить навык с сохранением прежней версии? [y/N]',{exact:true})).toBeVisible();
    };
    await packs(page);await pick(page).click();await yes(page).click();await ready();
    const bundled=readFileSync(skill,'utf8');
    const original=earlier(dir);
    await grant();
    await begin();
    await page.keyboard.press('Escape');
    await ready();
    expect(existsSync(backups)).toBe(false);
    expect(readFileSync(skill,'utf8')).toBe(original);
    await begin();
    writeFileSync(skill,original+'edit');
    await yes(page).click();await ready();
    expect(existsSync(backups)).toBe(false);
    expect(readFileSync(skill,'utf8')).toBe(original+'edit');
    await grant();
    await open();
    await expect(update).toHaveCount(0);
    await page.keyboard.press('Escape');
    writeFileSync(skill,original);
    await grant();
    mkdirSync(backups);
    await begin();
    await yes(page).click();await ready();
    const folders=readdirSync(backups);
    expect(folders).toHaveLength(1);
    expect(readFileSync(join(backups,folders[0],'docs-office','SKILL.md'),'utf8')).toBe(original);
    expect(readFileSync(skill,'utf8')).toBe(bundled);
    const dlg=await settings(page);
    await expect(dlg.locator('details div').filter({hasText:'Доверие к каталогу'})).toContainText('Нет');
    await page.keyboard.press('Escape');
    await grant();
    await open();
    await expect(dialog).toContainText('Совпадает с поставкой');
    await expect(update).toHaveCount(0);
    await page.keyboard.press('Escape');
  });
});
