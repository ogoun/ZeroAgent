import {test,expect} from '@playwright/test';
import {existsSync} from 'node:fs';
import {withLocalModel} from './test-model.js';

test('escape cancels project and schedule forms without sending typed values or accepting defaults',async({page},info)=>{
  let requests=0;
  await page.setViewportSize({width:390,height:844});
  await withLocalModel(page,info,(_,response)=>{requests++;response.writeHead(500).end()},async({ready})=>{
    const draft=page.getByLabel('Задача',{exact:true}), answer=page.locator('#answer');
    const folder=info.outputPath('unsubmitted-folder');
    const menu=async cmd=>{
      await page.getByLabel('Меню',{exact:true}).click();
      await page.locator('nav button[title="'+cmd+'"]').click();
      await expect(answer).toBeVisible();
      await expect(answer).toBeFocused();
    };
    const check=async()=>{
      await ready();
      await expect(draft).toHaveValue('оставить черновик');
      await expect(page.locator('.feed')).not.toContainText('unsubmitted-folder');
      expect(existsSync(folder)).toBe(false);
      expect(requests).toBe(0);
    };
    await draft.fill('оставить черновик');
    await menu('/project open');
    await answer.fill(folder);
    await answer.dispatchEvent('keydown',{key:'Escape',isComposing:true});
    await expect(answer).toHaveValue(folder);
    await answer.press('Escape');
    await check();
    await menu('/project draft');
    await answer.fill(folder);
    await answer.press('Enter');
    await expect(page.locator('.answer')).toContainText('Название проекта');
    await page.getByRole('button',{name:'Отмена (Esc)'}).click();
    await check();
    await menu('/schedule add');
    await answer.fill('every 3600');
    await answer.press('Enter');
    await expect(page.locator('.answer')).toContainText('Часовой пояс');
    await answer.press('Escape');
    await check();
  });
});

test('defer an unanswered question from a phone, find it in projects and resume without leaking its text',async({page},info)=>{
  const question='Как назвать результат?';
  const ask={index:0,id:'case',type:'function',function:{name:'ask_user',arguments:JSON.stringify({question})}};
  await page.setViewportSize({width:390,height:844});
  await withLocalModel(page,info,()=>ask,async({ready})=>{
    const draft=page.getByLabel('Задача',{exact:true}),answer=page.locator('#answer');
    const projects=page.getByRole('dialog',{name:'Проекты',exact:true});
    const open=async()=>{
      await page.getByLabel('Меню',{exact:true}).click();
      const response=page.waitForResponse(r=>r.url().endsWith('/api/settings')&&r.request().postDataJSON().projects===0);
      await page.locator('nav button[title="/projects"]').click();
      const body=await (await response).text();
      expect(body).not.toContain(question);
      expect(body).not.toContain('промежуточный текст');
      return projects.locator('article').first();
    };
    await draft.fill('Спроси меня');
    await draft.press('Enter');
    await answer.fill('промежуточный текст');
    await answer.press('Escape');
    await ready();
    await expect(page.locator('.decision')).toHaveCount(0);
    await expect(page.locator('.feed')).not.toContainText('промежуточный текст');
    await expect(await open()).toContainText('Нужен ответ');
    await expect(projects).toContainText('Ждут решения · 1');
    await projects.getByRole('button',{name:'Продолжить @0'}).click();
    await expect(page.locator('.answer')).toContainText('Номер задачи');
    await answer.fill('1');
    await answer.press('Enter');
    await expect(page.locator('.answer')).toContainText('Ответ >');
    await expect(answer).toHaveValue('');
    await answer.fill('Мой выбор');
    await answer.press('Enter');
    await ready();
    await expect(page.locator('.decision')).toHaveText('Ответ записан в журнал.');
    const row=await open();
    await expect(row).toContainText('Готово');
    await expect(row).not.toContainText('Нужен ответ');
    await expect(projects).toContainText('Ждут решения · 0');
    await expect(projects.getByRole('button',{name:'Продолжить @0'})).toHaveCount(0);
    await page.keyboard.press('Escape');
    await expect(projects).toHaveCount(0);
  });
});
