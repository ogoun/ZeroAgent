import {test,expect} from '@playwright/test';
import {existsSync,readFileSync,mkdirSync,writeFileSync,readdirSync} from 'node:fs';
import {resolve} from 'node:path';
import {withLocalModel} from './test-model.js';

for(const existing of [false,true])test('set up this folder '+(existing?'without touching its README and solution':'with no subfolder'),async({page},info)=>{
  let requests=0;
  await withLocalModel(page,info,(_,response)=>{requests++;response.writeHead(500).end()},async({cwd,ready})=>{
    const readme=resolve(cwd,'README.md'),link=resolve(cwd,'.zeroaimemory/solution.toml');
    const initial='agent_solution_id = "0b667bb1-f2af-4b9b-8dfd-2808f859b134"\nname = "Original"\n';
    if(existing){
      mkdirSync(resolve(cwd,'.zeroaimemory'));
      writeFileSync(link,initial);
      writeFileSync(readme,'# Existing\n');
    }
    const before=readdirSync(cwd);
    const question=page.locator('.answer');
    const choose=async(prompt,yes)=>{
      await expect(question).toContainText(prompt);
      await expect(question).toContainText('[y/N]');
      await page.getByText(yes?'Да (y)':'Нет (N)',{exact:true}).click();
    };
    for(const save of [false,true]){
      if(!save)await page.getByRole('button',{name:'Настроить текущую папку',exact:true}).click();
      else {
        const input=page.getByLabel('Задача',{exact:true});
        await input.fill('/project draft .');await input.press('Enter');
      }
      await expect(question).toContainText('Название проекта');
      await page.locator('#answer').fill('Лаборатория');
      await page.getByText('Ответить',{exact:true}).click();
      if(!existing){
        await choose('README.md',true);
        await choose('ZeroAIMemory',false);
      }
      await choose('по расписанию',false);
      await expect(page.locator('.feed')).toContainText(cwd);
      expect(readdirSync(cwd)).toEqual(before);
      await choose('в текущей папке',save);
      await ready();
      if(!save)expect(readdirSync(cwd)).toEqual(before);
    }
    expect(readFileSync(readme,'utf8')).toBe(existing?'# Existing\n':'# Лаборатория\n');
    expect(existsSync(link)).toBe(existing);
    if(existing)expect(readFileSync(link,'utf8')).toBe(initial);
    expect(readdirSync(cwd).filter(x=>x!=='README.md')).toEqual(before.filter(x=>x!=='README.md'));
    expect(requests).toBe(0);
  });
});
