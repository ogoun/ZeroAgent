import {test, expect} from '@playwright/test';
import {execFileSync} from 'node:child_process';
import {mkdirSync, writeFileSync, readFileSync} from 'node:fs';
import {resolve} from 'node:path';
import {fileURLToPath, pathToFileURL} from 'node:url';

const office = fileURLToPath(new URL('../examples/skills/docs-office/scripts/office.py',import.meta.url));
const draft = 'Черновик за апрель';
const title = 'Изменение числа заявок';
const probe = '</iframe><img src="https://invalid.invalid/pixel"><script>top.document.title="changed"</script>';
const sample = {
  title,
  sections:[{heading:'Что изменилось',points:['Наибольший прирост в мае.','В июне время ответа сократилось.']}],
  table:[['Месяц','Заявки','Ответ, мин'],['Апрель',-12,31],['Май',32,36],['Июнь',18,24]]
};
function build(dir, name, data, previous) {
  const file = name+'.json';
  writeFileSync(resolve(dir,file),JSON.stringify(data));
  const args = ['-I','-B','-X','utf8',office,'html',file,'--out',name];
  if(previous) args.push('--previous',previous);
  const output = execFileSync(process.env.BFG_TEST_PYTHON || 'python',args,{cwd:dir,encoding:'utf8'});
  const receipt = JSON.parse(output);
  expect(receipt.versions).toBe(previous?2:1);
  return pathToFileURL(resolve(dir,receipt.file)).href;
}

for(const width of [390,1280]) test('isolated HTML reports, versions and export '+width,async({page},info)=>{
  await page.setViewportSize({width,height:width===390?844:930});
  const dir = info.outputPath('workspace');
  mkdirSync(dir,{recursive:true});
  build(dir,'first',{title:draft,sections:[{heading:probe.slice(0,49),points:[probe]}],table:[['<b>','Code'],['</table>',probe.slice(0,20)]]});
  const report = build(dir,'second',sample,'first');
  const network = [];
  page.on('request',req=>{if(/^https?:/.test(req.url()))network.push(req.url());});
  await page.addInitScript(() => window === window.top && localStorage.setItem('zero.appearance.v1', JSON.stringify({language:'ru'})));
  await page.goto(report);
  await expect(page.locator('iframe')).toHaveCount(2);
  const selected = page.frameLocator('iframe:visible');
  await expect(selected.getByRole('heading',{level:1})).toHaveText(title);
  await expect(page.locator('iframe:visible')).toHaveAttribute('sandbox','');
  expect(await page.locator('iframe:visible').evaluate(el=>el.contentDocument===null)).toBe(true);
  await expect(selected.locator('.panel:visible b')).toHaveText(['-12','32','18']);
  for(const scope of [page,selected]){
    expect(await scope.locator('html').evaluate(el=>el.scrollWidth-el.clientWidth)).toBeLessThanOrEqual(1);
  }
  await page.screenshot({path:info.outputPath('report.png')});
  await selected.getByText('Ответ, мин',{exact:true}).first().click();
  await expect(selected.locator('.panel:visible b')).toHaveText(['31','36','24']);
  await selected.getByText('Данные',{exact:true}).click();
  await expect(selected.locator('table')).toBeHidden();
  await page.getByText('Версия 1',{exact:true}).click();
  await expect(selected.locator('h1')).toHaveText(draft);
  await expect(selected.locator('img,script,form,a,iframe')).toHaveCount(0);
  await expect(selected.locator('li')).toHaveText(probe);
  await expect(page).toHaveTitle(title);
  await page.getByText('Версия 2',{exact:true}).click();
  const waiting = page.waitForEvent('download');
  await page.getByRole('link',{name:'Скачать HTML'}).click();
  const item = await waiting;
  expect(item.suggestedFilename()).toBe('report-v2.html');
  const save = info.outputPath('report-v2.html');
  await item.saveAs(save);
  expect(readFileSync(save,'utf8')).not.toContain(draft);
  await page.addInitScript(() => window === window.top && localStorage.setItem('zero.appearance.v1', JSON.stringify({language:'ru'})));
  await page.goto(pathToFileURL(save).href);
  await expect(page.locator('iframe')).toHaveCount(1);
  await expect(page.locator('iframe')).toHaveAttribute('sandbox','');
  await expect(selected.locator('h1')).toHaveText(title);
  await selected.getByText('Ответ, мин',{exact:true}).first().click();
  await expect(selected.locator('.panel:visible b')).toHaveText(['31','36','24']);
  expect(network).toEqual([]);
});
