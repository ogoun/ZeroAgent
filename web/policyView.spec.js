import {test,expect} from '@playwright/test';
import {writeFileSync,mkdirSync} from 'node:fs';
import {join} from 'node:path';
import {randomUUID} from 'node:crypto';
import {withLocalModel} from './test-model.js';

for(const primary of [true,false]){
  test('policy uses the trusted instruction source and hides raw conditions · '+primary,async({page},info)=>{
    const home=info.outputPath('profile'),cwd=info.outputPath('workspace');
    const data=join(cwd,'.zero-agent');
    for(const dir of [home,data])mkdirSync(dir,{recursive:true});
    const marker=randomUUID(),instruction=randomUUID();
    writeFileSync(join(home,'config.toml'),'[[policy.rules]]\naction="deny"\ncommand="'+marker+'"\n');
    writeFileSync(join(data,'config.toml'),[
      '[[policy.rules]]','action="ask"','tool="memory_update_entry"',
      '[[policy.rules]]','action="allow"','path="'+marker+'"',
      '[[policy.rules]]','action="deny"','tool="bash"','command="'+marker+'"'
    ].join('\n'));
    const name=primary?'AGENTS.md':'CLAUDE.md';
    writeFileSync(join(cwd,'CLAUDE.md'),'Fallback');
    writeFileSync(join(cwd,name),'# Заголовок\n\n'+instruction);
    let calls=0,previews=0;
    page.on('request',req=>{
      if(req.url().endsWith('/api/workspace')&&req.postDataJSON().action==='preview')previews++;
    });
    await withLocalModel(page,info,(_,response)=>{calls++;response.writeHead(500).end()},async()=>{
      await page.setViewportSize({width:390,height:844});
      const draft=page.getByLabel('Задача',{exact:true});
      const settings=page.getByRole('dialog',{name:'Настройки',exact:true});
      const d=page.getByRole('dialog',{name:'Правила и инструкции',exact:true});
      const before=await page.locator('.feed').innerText();
      await draft.fill('Черновик');
      await page.getByLabel('Меню',{exact:true}).click();
      await page.getByRole('button',{name:'Настройки',exact:true}).click();
      async function open(){
        const response=page.waitForResponse(r=>r.url().endsWith('/api/settings')&&r.request().postDataJSON().policy);
        await settings.getByRole('button',{name:'Правила и инструкции'}).click();
        const result=await response;
        expect(result.status()).toBe(200);
        const text=await result.text();
        for(const value of [marker,instruction,home,cwd,'127.0.0.1'])expect(text).not.toContain(value);
        await expect(d).toBeVisible();
        return result.request().postDataJSON().id;
      }
      const id=await open();
      const post=payload=>page.evaluate(async payload=>(await fetch('/api/settings',{
        method:'POST',headers:{'X-ZeroAgent':sessionStorage.getItem('zeroagent')},body:JSON.stringify(payload)
      })).status,payload);
      expect(await post({id,policy:true,path:'AGENTS.md'})).toBe(400);
      expect(await post({id,policy:false})).toBe(400);
      expect(await post({id:0,policy:true})).toBe(409);
      await expect(d).toContainText('Подтверждение');
      await expect(d).toContainText('memory_update_entry');
      await expect(d).toContainText('Синхронизация плана ограничена');
      await expect(d).toContainText('Пропущено разрешений проекта · 1');
      await expect(d).toContainText('bash');
      await expect(d).not.toContainText('Fallback');
      await expect(d).not.toContainText(primary?'CLAUDE.md':'AGENTS.md');
      expect(previews).toBe(0);
      expect(await d.evaluate(n=>n.scrollWidth<=n.clientWidth)).toBe(true);
      await page.screenshot({path:info.outputPath('policy390.png')});
      await d.getByRole('button',{name:'Открыть '+name}).click();
      await expect(d.locator('h1')).toHaveText('Заголовок');
      await expect(d).toContainText(instruction);
      expect(previews).toBe(1);
      await d.getByRole('button',{name:'Скрыть '+name}).click();
      writeFileSync(join(cwd,name),'# Изменено');
      await d.getByRole('button',{name:'Открыть '+name}).click();
      await expect(d).toContainText('Файл недоступен');
      await expect(d).not.toContainText('Изменено');
      await expect(d).not.toContainText(instruction);
      await page.keyboard.press('Escape');
      await expect(d).toHaveCount(0);
      await expect(settings).toBeVisible();
      await open();
      await expect(d).toContainText('Требуется доверие');
      await expect(d).not.toContainText('memory_update_entry');
      await expect(d).not.toContainText('bash');
      await expect(d).not.toContainText(name);
      await expect(d).toContainText('Запрет');
      await page.keyboard.press('Escape');
      await page.keyboard.press('Escape');
      await expect(draft).toHaveValue('Черновик');
      expect(await page.locator('.feed').innerText()).toBe(before);
      expect(calls).toBe(0);
    });
  });
}
