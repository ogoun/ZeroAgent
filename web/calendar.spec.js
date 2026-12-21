import {test, expect} from '@playwright/test';
import {spawnSync} from 'node:child_process';
import {readdirSync,readFileSync,existsSync} from 'node:fs';
import {resolve} from 'node:path';
import {withLocalModel} from './test-model.js';

test('calendar and draft dates never schedule work or call a model on mobile',async({page},info)=>{
  let requests=0;
  await withLocalModel(page,info,(_,response)=>{requests++;response.writeHead(500).end();},
  async({ready,home,cwd,endpointUrl})=>{
    await page.setViewportSize({width:390,height:844});
    const dir=resolve(home,'projects');
    const db=resolve(dir,readdirSync(dir)[0],'schedule.db');
    const env={...process.env,ZA_LANG:'ru',ZA_HOME:home,LLAMA_URL:endpointUrl};
    delete env.ZAM_TOKEN;
    delete env.ZA_MEMORY_TOKEN;
    const cli=(...args)=>{
      const r=spawnSync(process.env.BFG_TEST_BIN||'bfg',['schedule',...args],{
        env,cwd,encoding:'utf8',input:'y\n',timeout:15000,windowsHide:true
      });
      expect(r.status,r.stderr).toBe(0);
      return r.stderr;
    };
    const menu=async(command)=>{
      await page.getByRole('button',{name:'Меню',exact:true}).click();
      await page.locator('nav button[title="/schedule '+command+'"]').click();
    };
    const preview=async(value,zone)=>{
      const input=page.getByLabel('Задача',{exact:true});
      await input.fill('/schedule preview');
      await input.press('Enter');
      await expect(page.locator('.accepted').last()).toHaveText('/schedule preview');
      for (const [label,text] of [['Расписание',value],['Часовой пояс',zone]]) {
        await expect(page.locator('.answer')).toContainText(label);
        await page.locator('#answer').fill(text);
        await page.getByText('Ответить',{exact:true}).click();
      }
      await ready();
    };
    expect(cli('calendar')).toContain('Нет ближайших сроков');
    await menu('calendar');
    const agenda=page.getByRole('dialog',{name:'Расписание',exact:true});
    await expect(agenda).toContainText('Нет ближайших сроков');
    await page.keyboard.press('Escape');
    await menu('preview');
    const rule=agenda.getByLabel('Правило');
    const zone=agenda.getByLabel('Часовой пояс');
    await rule.fill('every 59');
    await zone.fill('Europe/Moscow');
    await zone.press('Enter');
    await expect(agenda).toContainText('минимальный интервал');
    await rule.fill('at 2035-02-01T04:05:06Z');
    await rule.press('Enter');
    await expect(agenda).toContainText('2035-02-01 07:05:06+03:00');
    await rule.fill('0 9 * * 1-5');
    await expect(agenda.locator('time')).toHaveCount(0);
    await rule.press('Enter');
    await expect(agenda.locator('time')).toHaveCount(5);
    expect(await agenda.evaluate(d=>d.scrollWidth<=d.clientWidth)).toBe(true);
    await page.screenshot({path:info.outputPath('dates390.png')});
    await page.keyboard.press('Escape');
    expect(existsSync(db)).toBe(false);
    await expect(page.locator('.feed')).not.toContainText('/schedule preview');
    await ready();
    await preview('every 59','UTC');
    await expect(page.locator('.note').last()).toContainText('минимальный интервал');
    await preview('at 2035-02-01T04:05:06Z','Europe/Moscow');
    const card=page.locator('article.calendar').last();
    await expect(card.locator('time')).toHaveCount(1);
    await expect(card).toContainText('2035-02-01 07:05:06+03:00');
    await preview('0 9 * * 1-5','Europe/Moscow');
    await expect(card.locator('time')).toHaveCount(5);
    await expect(card).toContainText('Задание не сохранено');
    expect(existsSync(db)).toBe(false);
    const args=['add','--cron','0 9 * * 1-5','--timezone','Europe/Moscow','private task'];
    const slots=cli(...args,'--dry-run').match(/\d{4}-[^\s]+?\[Europe\/Moscow\]/g);
    expect(slots).toHaveLength(5);
    expect(cli(...args)).toContain('Задание 1 добавлено');
    const before=readFileSync(db);
    async function projects(){
      await page.getByRole('button',{name:'Меню',exact:true}).click();
      const request=page.waitForResponse(r=>r.url().endsWith('/api/settings')&&r.request().postDataJSON().projects===0);
      await page.locator('nav button[title="/projects"]').click();
      const response=await request;
      expect(response.status()).toBe(200);
      expect(await response.text()).not.toContain('private task');
      return page.getByRole('dialog',{name:'Проекты',exact:true});
    }
    const dialog=await projects();
    await expect(dialog.locator('time')).toHaveAttribute('datetime',slots[0].split('[')[0]);
    await expect(dialog.locator('time')).toContainText('По расписанию');
    await page.keyboard.press('Escape');
    await expect(dialog).toHaveCount(0);
    expect(cli('calendar').match(/\d{4}-[^\s]+?\[Europe\/Moscow\]/g)).toEqual(slots);
    await menu('calendar');
    await expect(agenda.locator('time')).toHaveCount(5);
    await expect(agenda).not.toContainText('private task');
    expect(await agenda.locator('time').evaluateAll(t=>t.map(v=>v.dateTime)))
      .toEqual(slots.map(t=>t.split('[')[0]));
    await page.keyboard.press('Escape');
    const input=page.getByLabel('Задача',{exact:true});
    await input.fill('/schedule calendar');
    await input.press('Enter');
    await expect(page.locator('.accepted').last()).toHaveText('/schedule calendar');
    await ready();
    for (const refresh of [false,true]) {
      if(refresh){await page.reload();await ready();}
      await expect(card).toContainText('Календарь активных заданий');
      await expect(card.locator('time')).toHaveCount(5);
      await expect(card).not.toContainText('private task');
      expect(await card.locator('time').evaluateAll(t=>t.map(v=>v.dateTime)))
        .toEqual(slots.map(t=>t.split('[')[0]));
      expect(await page.evaluate(()=>document.documentElement.scrollWidth)).toBe(390);
    }
    expect(readFileSync(db).equals(before)).toBe(true);
    cli('pause','1');
    await projects();
    await expect(dialog).toContainText('@0');
    await expect(dialog.locator('time')).toHaveCount(0);
    await page.keyboard.press('Escape');
    expect(cli('calendar')).toContain('Нет ближайших сроков');
    expect(requests).toBe(0);
  });
});
