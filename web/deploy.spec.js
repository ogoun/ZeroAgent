import {test, expect} from '@playwright/test';
import {execFileSync} from 'node:child_process';
import {createHash} from 'node:crypto';
import {mkdirSync, readFileSync, writeFileSync} from 'node:fs';
import {resolve} from 'node:path';
import {fileURLToPath,pathToFileURL} from 'node:url';

const site=fileURLToPath(new URL('../examples/skills/deploy/scripts/site.py',import.meta.url));
const sample={
  label:'Полевой справочник  ·  01',
  title:'Полярная связь',
  intro:'Три маршрута между островами. Поворачивайте участки линии, чтобы соединить станции.',
  sections:[
    {heading:'Управление',text:'Выберите участок стрелками или мышью. Нажмите пробел, чтобы повернуть его.'},
    {heading:'Новая попытка',text:'Нажмите R, чтобы начать уровень заново.'},
    {heading:'Обозначения',text:'Маршрут состоит из прямых участков и поворотов.'}
  ]
};
for(const width of [360,1280])test('static guide build and exact staging '+width,async({page},info)=>{
  const dir=info.outputPath('workspace');
  mkdirSync(dir,{recursive:true});
  await page.setViewportSize({width,height:width===360?780:820});
  const probe='<img src="https://invalid.invalid/pixel"><script>document.title="changed"</script>';
  writeFileSync(resolve(dir,'brief.json'),JSON.stringify({
    ...sample,sections:[...sample.sections,{heading:'Проверка разметки',text:probe}]
  }));
  function invoke(...args){
    const raw=execFileSync(process.env.BFG_TEST_PYTHON||'python',['-I','-B','-X','utf8',site,
      ...args,'--source','brief.json'],{cwd:dir,encoding:'utf8'});
    return JSON.parse(raw);
  }
  const outgoing=[];
  await page.route(/^https?:/,route=>{outgoing.push(route.request().url());return route.abort()});
  const built=invoke('build','--out','preview');
  const preview=pathToFileURL(resolve(dir,built.page)).href;
  await page.addInitScript(() => window === window.top && localStorage.setItem('zero.appearance.v1', JSON.stringify({language:'ru'})));
  await page.goto(preview);
  await expect(page).toHaveTitle(sample.title);
  await expect(page.locator('details[open]')).toHaveCount(1);
  await expect(page.locator('script,img,iframe')).toHaveCount(0);
  expect(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth)).toBe(true);
  await page.getByText('Новая попытка',{exact:true}).click();
  await expect(page.getByText(sample.sections[1].text)).toBeVisible();
  await page.getByText('Проверка разметки').click();
  await expect(page.getByText(probe,{exact:true})).toBeVisible();
  expect(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth)).toBe(true);
  expect(invoke('verify','--site','preview')).toEqual(built);
  const staged=invoke('stage','--site','preview','--out','release','--sha256',built.sha256);
  const raw=readFileSync(resolve(dir,staged.page));
  expect(createHash('sha256').update(raw).digest('hex')).toBe(built.sha256);
  await page.addInitScript(() => window === window.top && localStorage.setItem('zero.appearance.v1', JSON.stringify({language:'ru'})));
  await page.goto(pathToFileURL(resolve(dir,staged.page)).href);
  await expect(page.getByRole('heading',{name:sample.title})).toBeVisible();
  expect(outgoing).toHaveLength(0);
  await page.screenshot({path:info.outputPath('site.png'),fullPage:true});
});
