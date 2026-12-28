import {test,expect} from '@playwright/test';
import {withLocalModel} from './test-model.js';

function finish(_,res){
  res.writeHead(200,{'Content-Type':'text/event-stream'});
  for(const [delta,finish_reason] of [[{role:'assistant',content:'Ответ принят'},null],[{},'stop']])
    res.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
  res.end('data: [DONE]\n\n');
}

test('composer recalls accepted messages, collapses consecutive repeats and only sends on Enter',async({page},info)=>{
  await withLocalModel(page,info,finish,async({ready})=>{
    const field=page.locator('.composer textarea');
    const previous='Проверь первый раздел 🧭\nИ напиши вывод';
    const key=async(name,value)=>{
      await field.press(name);
      await expect(field).toHaveValue(value);
    };
    // The test fixture used the mode menu and answered a trust confirmation.
    await key('ArrowUp','');
    let actions=0;
    page.on('request',r=>{if(r.url().endsWith('/api/act'))actions++});
    for(const [i,text] of [previous,'Далее','Далее'].entries()){
      if(i===2)await key('ArrowUp',text);
      else await field.fill(text);
      await field.press('Enter');
      await expect(page.locator('.delta')).toHaveCount(i+1);
      await ready();
      await expect(field).toHaveValue('');
    }
    await key('ArrowUp','Далее');
    await key('ArrowUp',previous);
    await key('ArrowUp',previous);
    await key('ArrowDown','Далее');
    await key('ArrowDown','');
    await key('ArrowDown','');
    expect(actions).toBe(3);

    await page.reload();
    await ready();
    await key('ArrowUp','Далее');
    await key('ArrowUp',previous);
    await field.evaluate(el=>el.setSelectionRange(2,2));
    await key('ArrowDown',previous);
    expect(await field.evaluate(el=>el.selectionStart)).toBeGreaterThan(previous.indexOf('\n'));
    await field.press('Control+End');
    await field.press('!');
    await key('ArrowDown',previous+'!');
    await field.fill('Новый черновик');
    await key('ArrowUp','Новый черновик');
    await field.fill('');
    await key('Shift+ArrowUp','');
    await field.dispatchEvent('keydown',{key:'ArrowUp',isComposing:true});
    await expect(field).toHaveValue('');
    await key('ArrowUp','Далее');
    await field.selectText();
    await key('ArrowUp','Далее');
    await key('Control+ArrowUp','Далее');
    expect(actions).toBe(3);
  });
});

test('history separates chats and recalls only the caption, never files, forms or menu actions',async({page},info)=>{
  await withLocalModel(page,info,finish,async({ready})=>{
    const field=page.locator('.composer textarea');
    const caption='Посмотри пример 🧭';
    const picker=page.waitForEvent('filechooser');
    await page.getByLabel('Прикрепить файл').click();
    await (await picker).setFiles({name:'one.txt',mimeType:'text/plain',buffer:Buffer.from('data')});
    await expect(page.locator('.composer .attachment')).toHaveCount(1);
    await field.fill(caption);
    await page.getByLabel('Отправить',{exact:true}).click();
    await expect(page.locator('.delta')).toHaveCount(1);
    await ready();
    await page.locator('.catalog>button').click();
    await page.locator('nav button[title="/project open"]').click();
    await page.locator('#answer').fill('unsent-path');
    await page.locator('#answer').press('ArrowUp');
    await expect(page.locator('#answer')).toHaveValue('unsent-path');
    await page.locator('#answer').press('Escape');
    await ready();
    await page.locator('nav button').first().click();
    await expect(page.locator('.path strong')).toHaveText('Общий разговор');
    await ready();
    await field.press('ArrowUp');
    await expect(field).toHaveValue('');
    await page.locator('.composer').getByText('К проекту',{exact:true}).click();
    await expect(page.locator('.path strong')).not.toHaveText('Общий разговор');
    await ready();
    await field.press('ArrowUp');
    await expect(field).toHaveValue(caption);
    await expect(page.locator('.composer .attachment')).toHaveCount(0);
  });
});
