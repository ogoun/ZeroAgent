import {test, expect} from '@playwright/test';
import {existsSync, readFileSync, writeFileSync, mkdirSync} from 'node:fs';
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
const trust=dlg=>dlg.locator('details div').filter({hasText:'Доверие к каталогу'});

test('inventory scopes MCP to the trusted project and compares bundled files without revealing content',async({page},info)=>{
  test.setTimeout(65000);
  const home=info.outputPath('profile'),cwd=info.outputPath('workspace');
  const marker='private-description-should-not-be-sent';
  const entry=(project,alias)=>[
    '[[mcp]]','project = '+JSON.stringify(project),'alias = "'+alias+'"',
    'tool = "review"','description = "'+marker+'"',
    'program = '+JSON.stringify(join(home,'unused.exe')),
    'program_blake3 = "'+'a'.repeat(64)+'"','catalog_blake3 = "'+'b'.repeat(64)+'"','max_argument_bytes = 270',
  ].join('\n')+'\n';
  mkdirSync(home,{recursive:true});
  writeFileSync(join(home,'config.toml'),entry(cwd,'local_review')+entry(join(home,'other'),'outside'));
  for(let i=0;i<38;i++){
    const name='office-review-'+String(i).padStart(2,'0'),dir=join(home,'skills',name);
    mkdirSync(dir,{recursive:true});
    writeFileSync(join(dir,'SKILL.md'),'---\nname: '+name+'\ndescription: '+marker+'\n---\nBody\n');
  }
  await page.setViewportSize({width:390,height:780});
  await withLocalModel(page,info,offline,async({ready})=>{
    const open=async()=>{
      const dlg=await settings(page);
      await dlg.getByText('Навыки и MCP',{exact:true}).click();
      const pending=page.waitForResponse(r=>r.url().endsWith('/api/settings'));
      await dlg.getByRole('button',{name:'Показать состав'}).click();
      const payload=await (await pending).text();
      for(const value of [home,'unused.exe',marker,'outside','a'.repeat(64)])expect(payload).not.toContain(value);
      await expect(dlg).toContainText('office-review-00');
      await dlg.getByRole('button',{name:'Ещё',exact:true}).click();
      await expect(dlg).toContainText('office-review-37');
      await expect.poll(()=>dlg.evaluate(el=>el.scrollWidth-el.clientWidth)).toBe(0);
      return dlg;
    };
    await packs(page);
    await pick(page).click();
    await yes(page).click();
    await ready();
    let dlg=await open();
    await expect(dlg).not.toContainText('mcp_local_review');
    await expect(dlg).not.toContainText('Сравнение папки');
    const grant=async()=>{
      await dlg.getByRole('button',{name:'Доверие',exact:true}).click();
      await yes(page).click();
      await ready();
    };
    await grant();
    dlg=await open();
    await expect(dlg).toContainText('Совпадает с поставкой');
    await expect(dlg).toContainText('mcp_local_review');
    await expect(dlg).toContainText('270 байт аргументов · [y/N]');
    await page.keyboard.press('Escape');
    const folder=join(cwd,'.zero-agent','skills','docs-office');
    writeFileSync(join(folder,'SKILL.md'),marker);
    writeFileSync(join(folder,'extra.txt'),marker);
    dlg=await open();
    await expect(dlg).not.toContainText('mcp_local_review');
    await grant();
    dlg=await open();
    await expect(dlg).toContainText('Изменено 1 · отсутствует 0 · добавлено 1');
    await page.keyboard.press('Escape');
  });
});

test('phone previews and installs a bundled skill only after confirmation, then requires trust',async({page},info)=>{
  test.setTimeout(65000);
  await page.setViewportSize({width:390,height:780});
  await withLocalModel(page,info,offline,async({cwd,ready})=>{
    const dir=join(cwd,'.zero-agent','skills','docs-office');
    await packs(page);
    await expect(page.locator('.choices button')).toHaveCount(13);
    await expect(page.getByRole('button',{name:/Сроки и зависимости · pm/})).toBeVisible();
    await expect(page.getByRole('button',{name:/Метаданные страниц · marketing-seo/})).toBeVisible();
    await expect(page.getByRole('button',{name:/Опыт для резюме · career/})).toBeVisible();
    await expect(page.getByRole('button',{name:/Сверка операций · compliance-finance/})).toBeVisible();
    await expect(page.getByRole('button',{name:/Подпись документов · docuseal/})).toBeVisible();
    await expect(page.getByRole('button',{name:/Изображения в ComfyUI · comfy/})).toBeVisible();
    await expect(pick(page)).toBeInViewport();
    await expect(page.getByRole('button',{name:'Отмена',exact:true})).toBeInViewport();
    await page.getByRole('button',{name:'Отмена',exact:true}).click();
    await ready();
    expect(existsSync(dir)).toBe(false);
    await packs(page);
    await page.getByRole('button',{name:/Сверка операций · compliance-finance/}).click();
    await expect(page.locator('.feed')).toContainText('compliance-finance · из поставки bfg');
    await expect(page.locator('.feed')).toContainText('scripts/reconcile.py');
    await page.getByRole('button',{name:'Нет (N)'}).click();
    await ready();
    expect(existsSync(join(cwd,'.zero-agent','skills','compliance-finance'))).toBe(false);
    await packs(page);
    await pick(page).click();
    const question=page.getByText('Установить навык в эту папку? [y/N]',{exact:true});
    await expect(question).toBeVisible();
    await expect(page.locator('body')).toContainText(/docs-office · из поставки bfg · SHA-256 [a-f0-9]{64}/i);
    await expect(page.locator('body')).toContainText('SKILL.md');
    await page.reload();
    await expect(question).toBeVisible();
    await page.getByRole('button',{name:'Нет (N)'}).click();
    await ready();
    expect(existsSync(dir)).toBe(false);
    await packs(page);
    await pick(page).click();
    await yes(page).click();
    await ready();
    const skill=join(dir,'SKILL.md');
    const before=readFileSync(skill,'utf8');
    expect(before).toContain('docs-office');
    expect(existsSync(join(dir,'skills.lock'))).toBe(true);
    const dlg=await settings(page);
    await expect(trust(dlg)).toContainText('Нет');
    await dlg.getByRole('button',{name:'Доверие',exact:true}).click();
    await yes(page).click();
    await ready();
    await packs(page);
    await pick(page).click();
    await ready();
    await expect(page.locator('body')).toContainText('Папка навыка уже существует');
    expect(readFileSync(skill,'utf8')).toBe(before);
  });
});

test('pack installation refuses read only mode and a changed trust set during preview',async({page},info)=>{
  await withLocalModel(page,info,offline,async({cwd,ready})=>{
    const mode=page.getByLabel('Режим работы');
    await mode.selectOption('read-only');
    await expect(mode).toHaveValue('read-only');
    await ready();
    await packs(page);
    await ready();
    await expect(page.locator('body')).toContainText('Для установки навыка выберите режим');
    await mode.selectOption('auto');
    await expect(mode).toHaveValue('auto');
    await ready();
    await packs(page);
    await pick(page).click();
    await expect(yes(page)).toBeVisible();
    writeFileSync(join(cwd,'AGENTS.md'),'changed during preview');
    await yes(page).click();
    await ready();
    await expect(page.locator('body')).toContainText('Доверие или файлы проекта изменились');
    await packs(page);
    await ready();
    await expect(page.locator('body')).toContainText('Сначала проверьте проект.');
    expect(existsSync(join(cwd,'.zero-agent','skills'))).toBe(false);
  });
});
