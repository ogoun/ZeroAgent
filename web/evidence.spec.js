import {test, expect} from '@playwright/test';
import {withLocalModel} from './test-model.js';
import {join} from 'node:path';
import {readFileSync} from 'node:fs';
import {createHash} from 'node:crypto';

const target = process.env.BFG_EVIDENCE_DIR;
test('capture an authenticated decision on desktop and mobile', async ({page},info) => {
  test.skip(!target, 'npm run evidence creates an isolated output directory');
  const args = {question:'Какую проверку выполнить первой?',options:['Сборка','Тесты']};
  const tool = {index:0,id:'choice',type:'function',
    function:{name:'ask_user',arguments:JSON.stringify(args)}};
  await withLocalModel(page, info, () => tool, async ({ready}) => {
    // Pairing is finished. No login page or live provider in this recording.
    await expect(page.getByLabel('Одноразовый код')).toHaveCount(0);
    const hash=bytes=>createHash('sha256').update(bytes).digest('hex');
    for (const asset of ['app.js','app.css','timeline.js','timeline.css','peers.js','peers.css','login.css','attachment.js','csv.js','attachment.css','dictation.js','dictation.css','markdown.js','markdown.css','artifact.js','artifact.css','tree.css','templates.js','templates.css','wiki.js','wiki.css']){
      const response=await page.request.get(new URL('/'+asset,page.url()).href);
      expect(response.status()).toBe(200);
      const local=new URL('../crates/zero-agent/src/ui/assets/'+asset,import.meta.url);
      expect(hash(await response.body()),'Rebuild bfg with current '+asset).toBe(hash(readFileSync(local)));
    }
    await page.setViewportSize({width:1280,height:800});
    await page.screencast.start({path:join(target,'session.webm'),size:{width:1280,height:800}});
    try {
      await page.getByLabel('Задача',{exact:true}).fill('Уточни порядок проверки проекта');
      await page.getByLabel('Отправить',{exact:true}).click();
      const choices = page.locator('.choices button');
      for (const [label,width,height] of [['desktop',1280,800],['mobile',390,844]]) {
        await page.setViewportSize({width,height});
        await expect(choices).toHaveText(args.options);
        await expect(choices.last()).toBeInViewport({ratio:0.99});
        await expect.poll(()=>page.locator('.stream').evaluate(el=>
          el.scrollHeight-el.scrollTop-el.clientHeight)).toBeLessThan(2);
        expect(await page.locator('.accepted').last().evaluate(el=>el.clientHeight)).toBeLessThan(70);
        expect(await page.evaluate(()=>document.body.scrollWidth)).toBeLessThanOrEqual(width);
        await page.screenshot({path:join(target,label+'.png'), animations:'disabled'});
      }
      await choices.last().click();
      await ready();
      await expect(page.locator('.decision')).toHaveText(['Ответ записан в журнал.']);
      await expect(choices).toHaveCount(0);
      await expect(page.locator('.feed')).toContainText('Ответ принят');
      await page.screenshot({path:join(target,'answered.png'),animations:'disabled'});
    } finally {
      await page.screencast.stop();
    }
  });
});
