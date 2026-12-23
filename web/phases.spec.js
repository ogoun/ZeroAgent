import {test, expect} from '@playwright/test';
import {createHash} from 'node:crypto';
import {withLocalModel} from './test-model.js';

test('phases require explicit consent and stay linked to the recorded verification',async({page},info)=>{
  test.setTimeout(55000);
  const steps=['Анализ › Прочитать пример','Анализ › Выбрать проверку','Проверка › Запустить команду'];
  const hash=createHash('sha256').update(JSON.stringify(steps)).digest('hex');
  let n=0, first;
  const tool=(name,args)=>({index:0,id:'p'+n,type:'function',function:{name,arguments:JSON.stringify(args)}});
  await withLocalModel(page,info,(messages,response)=>{
    n++;
    if(n===1)first=messages.map(m=>m.content).join('\n');
    if(n===1 || n===3)return tool('plan_update',{items:steps.map((step,i)=>({
      step,status:n===1 && i===2?'in_progress':'completed'
    }))});
    if(n===2)return tool('bash',{cmd:'echo VERIFIED'});
    response.writeHead(200,{'Content-Type':'text/event-stream'});
    for(const [delta,finish_reason] of [[{role:'assistant',content:'Проверка прошла'},null],[{},'stop']])
      response.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
    response.end('data: [DONE]\n\n');
  },async({ready})=>{
    await page.setViewportSize({width:390,height:780});
    const button=name=>page.getByRole('button',{name,exact:true});
    const answer=async(prompt,text)=>{
      await expect(page.locator('.answer label')).toContainText(prompt);
      await page.locator('#answer').fill(text);
      await button('Ответить').click();
    };
    for(const approve of [false,true]){
      await button('Меню').click();
      await button('Составить план').click();
      await answer('Цель задачи','Проверь пример');
      await answer('Команда проверки','echo VERIFIED');
      await answer('Название фазы 1','Анализ');
      await answer('Шаги фазы','Прочитать пример | Выбрать проверку');
      await answer('Название фазы 2','Проверка');
      await answer('Шаги фазы','Запустить команду');
      await answer('Название фазы 3','');
      await expect(page.locator('#prompt')).toBeFocused();
      await page.reload();
      await expect(page.locator('.answer')).toContainText('Утвердить план');
      await expect(page.locator('#prompt')).toBeFocused();
      await expect(page.locator('.feed')).toContainText(hash);
      await expect(page.locator('.feed')).toContainText('echo VERIFIED');
      expect(n).toBe(0);
      if(!approve){
        await button('Нет (N)').click();
        await ready();
        expect(n).toBe(0);
      }
    }
    await button('Да (y)').click();
    await ready();
    expect(n).toBe(4);
    expect(first).toContain(JSON.stringify(steps));
    await expect(page.locator('.feed')).toContainText('Проверка прошла');
    const plans=page.locator('article.plan');
    await expect(plans).toHaveCount(2);
    await expect(plans.first()).toContainText('Проверка · В работе · 0/1');
    await expect(plans.last()).toContainText('Анализ · Выполнено · 2/2');
    await expect(plans.last()).toContainText('Проверка · Выполнено · 1/1');
    await expect(plans.last()).toContainText('Утверждённый план совпадает');
    await expect(plans.last()).toContainText(hash);
    await page.reload();
    await expect(plans).toHaveCount(2);
    await plans.last().getByText('Проверки запуска').click();
    await ready();
    const report=page.getByRole('dialog',{name:'План и проверки'});
    await expect(report).toContainText('код 0 · echo VERIFIED');
    await expect(report).toContainText('Фаза 2 · Проверка · Выполнено · 1/1');
    await page.keyboard.press('Escape');
    await expect(report).toHaveCount(0);
    expect(await page.evaluate(()=>document.documentElement.scrollWidth)).toBe(390);
    expect(n).toBe(4);
  },{script:true});
});
