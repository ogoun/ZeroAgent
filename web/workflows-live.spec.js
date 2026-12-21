import {test,expect} from '@playwright/test';
import {DatabaseSync} from 'node:sqlite';
import {existsSync,readFileSync,readdirSync} from 'node:fs';
import {join} from 'node:path';
import {createHash} from 'node:crypto';
import {withLocalModel} from './test-model.js';

const button=(page,name)=>page.getByRole('button',{name,exact:true});
const field=page=>page.getByLabel('Задача',{exact:true});
const read=(cwd,path)=>readFileSync(join(cwd,path),'utf8');
const digest=text=>createHash('sha256').update(text).digest('hex');
const idle=page=>expect(page.locator('.badge')).toHaveText('Готов к работе',{timeout:150000});
async function send(page,text){
  await field(page).fill(text);
  await page.getByLabel('Отправить',{exact:true}).click();
}
function evidence(home){
  const root=join(home,'projects');
  const db=new DatabaseSync(join(root,readdirSync(root)[0],'journal.db'),{readOnly:true});
  try{
    const rows=db.prepare("SELECT kind,hex(run_id) AS run,payload FROM events WHERE kind IN ('file.changed','control.ack','model.usage') ORDER BY seq").all();
    const events=kind=>rows.filter(r=>r.kind===kind);
    const calls=events('model.usage').map(e=>JSON.parse(e.payload).usage);
    expect(calls.length).toBeGreaterThan(1);
    expect(new Set(rows.map(e=>e.run)).size).toBe(1);
    return {changes:events('file.changed').length,acks:events('control.ack').length,
      calls:calls.length,...Object.fromEntries(['input','cached','output'].map(k=>[k,calls.reduce((n,x)=>n+x[k],0)]))};
  }finally{db.close()}
}

test.beforeEach(async({page})=>{
  test.skip(!process.env.BFG_TEST_LLAMA,'Needs a running local model');
  test.setTimeout(240000);
  await page.setViewportSize({width:390,height:844});
});

test('S9 live pause on the first edit and replace the unfinished step after reload',async({page},info)=>{
  await withLocalModel(page,info,null,async({cwd,home,ready})=>{
    await send(page,'Сначала через plan_update составь план из двух шагов. Затем выполни строго по порядку, отдельными вызовами edit. Первый шаг — создать kept.txt с единственным словом KEEP. Второй шаг — создать old.txt с единственным словом OLD. Никаких других файлов и команд. Отмечай выполненные шаги в плане.');
    await expect.poll(()=>existsSync(join(cwd,'kept.txt')),{timeout:100000,intervals:[50,100]}).toBe(true);
    await button(page,'Пауза').click();
    await idle(page);
    const kept=read(cwd,'kept.txt');
    expect(kept.trim()).toBe('KEEP');
    expect(existsSync(join(cwd,'old.txt'))).toBe(false);
    await page.reload();
    await ready();
    await send(page,'/resume');
    await page.getByLabel(/Номер задачи/).fill('1');
    await button(page,'Ответить').click();
    const replacement='Создать new.txt с единственным словом NEW';
    await field(page).fill(replacement);
    await page.locator('article.plan li').filter({hasText:'old.txt'}).getByRole('button',{name:'Заменить шаг',exact:true}).click();
    await expect(field(page)).toHaveValue(/^Замени шаг «.*old\.txt.*» на «Создать new\.txt с единственным словом NEW»$/);
    await expect(page.getByRole('checkbox',{name:'Поправка к плану'})).toBeChecked();
    await button(page,'Поправить сейчас').click();
    await expect.poll(async()=>existsSync(join(cwd,'new.txt')) || await page.locator('.badge').textContent()==='Готов к работе',{timeout:100000}).toBe(true);
    await idle(page);
    expect(existsSync(join(cwd,'new.txt'))).toBe(true);
    await expect(page.locator('article.plan').last()).toContainText('Выполнено · '+replacement);
    expect(read(cwd,'new.txt').trim()).toBe('NEW');
    expect(read(cwd,'kept.txt')).toBe(kept);
    expect(existsSync(join(cwd,'old.txt'))).toBe(false);
    const audit=evidence(home);
    expect(audit.changes).toBe(2);
    expect(audit.acks).toBeGreaterThanOrEqual(2);
    console.log('S9-proof',JSON.stringify({...audit,kept:digest(kept),new:digest(read(cwd,'new.txt')),oldExists:false}));
  },{live:true});
});

test('S3 live plan, HTML project, three checks and isolated local release',async({page},info)=>{
  // This command reads model output as text only. It runs in isolated Python, creates a
  // new directory only after all checks pass and never replaces an existing release.
  const markers=['<title>North</title>','<h1>Polar</h1>','<p>Open daily</p>'];
  const command="python -I -c \"from pathlib import Path; s=Path('index.html').read_bytes(); assert all(x in s for x in [b'<title>North</title>',b'<h1>Polar</h1>',b'<p>Open daily</p>']); Path('dist').mkdir(); Path('dist/index.html').write_bytes(s); print('PUBLISHED_3_TESTS')\"";
  const goal='Создай статическую страницу без скриптов и внешних ресурсов. В SPEC.md запиши требования. Через edit напиши index.html с <!doctype html>, '+markers.join(', ')+'. Для тестов и выкладки в dist выполни ровно указанную команду проверки без изменений через bash один раз. Другие команды не нужны. Обновляй план через plan_update до завершения каждого шага. При успехе напиши итог.';
  await withLocalModel(page,info,null,async({cwd,home,ready})=>{
    const answer=async(prompt,text)=>{
      await expect(page.locator('.answer label')).toContainText(prompt);
      await page.locator('#answer').fill(text);
      await button(page,'Ответить').click();
    };
    await button(page,'Меню').click();
    await button(page,'Составить план').click();
    await answer('Цель задачи',goal);
    await answer('Команда проверки',command);
    await answer('Название фазы 1','Проект');
    await answer('Шаги фазы','Спецификация в SPEC.md | Страница index.html');
    await answer('Название фазы 2','Выпуск');
    await answer('Шаги фазы','Проверить и выложить в dist');
    await answer('Название фазы 3','');
    await expect(page.locator('.answer')).toContainText('Утвердить план');
    expect(existsSync(join(cwd,'SPEC.md'))).toBe(false);
    expect(existsSync(join(cwd,'dist'))).toBe(false);
    await button(page,'Да (y)').click();
    await expect.poll(()=>existsSync(join(cwd,'dist/index.html')),{timeout:165000}).toBe(true);
    await idle(page);
    const spec=read(cwd,'SPEC.md');
    const pageText=read(cwd,'index.html');
    expect(spec).toContain('Polar');
    expect(pageText).toMatch(/<!doctype html>/i);
    for(const text of markers)expect(pageText).toContain(text);
    expect(pageText).not.toMatch(/<script|https?:|<iframe|\son\w+\s*=/i);
    expect(read(cwd,'dist/index.html')).toBe(pageText);
    await page.reload();
    await ready();
    const card=page.locator('article.plan').last();
    await expect(card).toContainText('Утверждённый план совпадает');
    await card.getByText('Проверки запуска').click();
    await ready();
    const report=page.getByRole('dialog',{name:'План и проверки'});
    await expect(report).toContainText('код 0 · '+command);
    await expect(report).toContainText('Выпуск · Выполнено · 1/1');
    await page.keyboard.press('Escape');
    await expect(report).toHaveCount(0);
    console.log('S3-proof',JSON.stringify({...evidence(home),spec:digest(spec),page:digest(pageText),checks:3,release:'dist/index.html'}));
  },{live:true});
});
