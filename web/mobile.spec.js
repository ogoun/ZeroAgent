import {test, expect} from '@playwright/test';
import {withLocalModel} from './test-model.js';

test.describe('touch chat', () => {
  test.use({viewport:{width:360,height:740},isMobile:true,hasTouch:true});

  test('keyboard, multiline draft, reachable approval and rotation', async ({page},info)=>{
    test.setTimeout(65000);
    const cmd=process.platform==='win32'?'Set-Content -LiteralPath sample.txt -Value after':'touch sample.txt';
    const tool={index:0,id:'edit-sample',type:'function',function:{name:'bash',arguments:JSON.stringify({cmd})}};
    const snap=name=>page.screenshot({path:info.outputPath(name+'.png'),animations:'disabled'});
    const fits=async()=>expect(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth)).toBe(true);
    const within=async (locator,top,bottom)=>{
      await expect(locator).toBeVisible();
      const box=await locator.boundingBox();
      expect(box.y).toBeGreaterThanOrEqual(top-1);
      expect(box.y+box.height).toBeLessThanOrEqual(bottom+1);
    };
    const keyboard=(height,offsetTop=0,scale=1)=>page.evaluate(([height,offsetTop,scale])=>{
      for(const [name,value] of Object.entries({height,offsetTop,scale}))
        Object.defineProperty(visualViewport,name,{value,configurable:true});
      visualViewport.dispatchEvent(new Event('resize'));
    },[height,offsetTop,scale]);
    await withLocalModel(page,info,()=>tool,async ({ready})=>{
      const mode=page.getByLabel('Режим работы');
      await mode.selectOption('ask');
      await expect(mode).toHaveValue('ask');
      await ready();
      const task=page.getByLabel('Задача',{exact:true});
      const send=page.getByLabel('Отправить',{exact:true});
      await task.fill('Поменяй файл');
      await task.press('Enter');
      await expect(task).toHaveValue('Поменяй файл\n');
      await task.pressSequentially('sample.txt');
      for (const width of [320,360,390,430]) {
        await page.setViewportSize({width,height:740});
        await keyboard(378,20);
        await within(task,20,398);
        await within(send,20,398);
        await fits();
        for(const target of await page.locator('.composer .tools :is(button,select)').all()){
          const box=await target.boundingBox();
          expect(Math.min(box.width,box.height)).toBeGreaterThanOrEqual(44);
          expect(box.x+box.width).toBeLessThanOrEqual(width);
        }
        if(width===360 || width===390) await snap('draft'+width);
      }
      await keyboard(200,40,2);
      expect(await page.locator('html').evaluate(e=>e.style.getPropertyValue('--visual-h'))).toBe('');
      await keyboard(740);
      await page.setViewportSize({width:360,height:740});
      await send.tap();
      const reject=page.locator('.answer').getByRole('button',{name:'Нет (N)',exact:true});
      await expect(page.locator('#prompt')).toBeFocused();
      await within(reject,0,740);
      await expect(page.locator('#prompt')).toHaveText(/^Требуется подтверждение · .*\d{1,2}:\d{2}/);
      await snap('approval');
      const reason=page.getByLabel('Причина отказа');
      await reason.fill('Файл нужен для сравнения');
      await keyboard(346,14);
      await within(reason,14,360);
      await within(reject,14,360);
      await expect(page.locator('.answer .primary')).toBeDisabled();
      await snap('reason');
      await reject.tap();
      await ready();
      await keyboard(740);
      await page.setViewportSize({width:844,height:390});
      await keyboard(390);
      await fits();
      await within(task,0,390);
      await within(send,0,390);
      await expect(page.locator('.decision')).toHaveText(['Отказ записан в журнал.']);
      await snap('landscape');
      await page.setViewportSize({width:320,height:640});
      const switchTo=async language=>{
        await page.evaluate(language=>localStorage.setItem('zero.appearance.v1', JSON.stringify({language,theme:'dark'})),language);
        await page.reload();
        await expect(page.locator('html')).toHaveAttribute('lang',language);
      };
      await switchTo('en');
      const draft=page.locator('.composer textarea');
      await expect(draft).toBeEnabled();
      await draft.fill('Read the project\nand explain the tests.');
      await keyboard(322,8);
      await within(draft,8,330);
      await within(page.locator('button.submit'),8,330);
      await fits();
      await snap('english');
      await keyboard(640);
      await page.locator('.shortcut').tap();
      const search=page.locator('dialog.palette input');
      await expect(search).toBeVisible();
      await keyboard(260,12);
      await within(search,12,272);
      await within(page.locator('dialog.palette section'),12,272);
      await fits();
      await page.keyboard.press('Escape');
      await keyboard(640);
      await switchTo('ru');
      await ready();
    });
  });
});

// Пункт должен помещаться целиком и быть доступен после прокрутки.
// Проверка по ширине body одна не видит обрезку внутри меню.
async function reachable(buttons) {
  for (const button of await buttons.all()) {
    await button.click({trial:true});
    await expect(button).toBeInViewport({ratio:0.99});
    const clipped=await button.evaluate(b=>b.scrollWidth>b.clientWidth || b.scrollHeight>b.clientHeight);
    expect(clipped,await button.innerText()).toBe(false);
  }
}

test('390 px: project menu, palette and command acknowledgements', async ({page},info)=>{
  test.setTimeout(75000);
  const errors=[];
  page.on('pageerror',err=>errors.push(err.message));
  let generations=0;
  await withLocalModel(page,info,(_,res)=>{generations++;res.writeHead(500).end();},async ({ready})=>{
    await page.setViewportSize({width:390,height:844});
    const fits=async()=>expect(await page.evaluate(()=>document.documentElement.scrollWidth)).toBe(390);
    const menu=page.getByLabel('Меню',{exact:true});
    await menu.click();
    const tree=page.locator('.catalog>button');
    await expect(tree).toHaveAttribute('aria-expanded','false');
    await tree.click();
    await expect(tree).toHaveAttribute('aria-expanded','true');
    await expect(page.locator('.catalog [aria-current=page]')).toBeVisible();
    await expect(page.locator('.catalog button[title="/project open"]')).toBeVisible();
    await expect(page.getByRole('dialog',{name:'Проекты',exact:true})).toHaveCount(0);
    const buttons=page.locator('aside button:visible');
    const commands=await page.locator('nav > button[title]').evaluateAll(items=>items.map(b=>b.title));
    expect(new Set(commands).size).toBeGreaterThanOrEqual(31);
    await reachable(buttons);
    await fits();
    await tree.click();
    await expect(page.locator('.catalog [aria-current=page]')).toBeHidden();
    await page.getByLabel('Закрыть меню').click({position:{x:370,y:50}});
    await page.getByLabel('Палитра команд').click();
    const palette=page.getByRole('dialog',{name:'Команды'});
    await expect(palette.locator('code')).toHaveText(['/chat',...commands,'/help']);
    await reachable(palette.locator('section button'));
    await expect(palette.getByLabel('Поиск команды')).toBeInViewport();
    await fits();
    await palette.getByText('Esc',{exact:true}).click();
    await page.locator('header .path').click();
    const files=page.getByRole('dialog',{name:'Проект'});
    await expect(files.getByLabel('Найти в папке')).toBeVisible();
    await expect(files.locator('.fx-bar')).toBeInViewport({ratio:0.99});
    await files.getByLabel('Закрыть окно (Esc)').click();
    for (const command of ['/history','/journal','/progress','/cost',
      '/files','/checkpoints','/skills','/inspect','/evidence','/stats','/network',
      '/resources','/schedule','/schedule history','/memory status','/memory activity','/memory outbox']) {
      await menu.click();
      await page.locator('nav button[title="'+command+'"]').click();
      await expect(page.locator('aside')).toBeHidden();
      const tab={'/stats':'Время','/cost':'Расход','/network':'Сеть'}[command];
      const name={'/files':'Проект','/checkpoints':'Проект','/memory activity':'История памяти','/memory outbox':'Очередь памяти',
        '/inspect':'Состав контекста','/evidence':'План и проверки','/progress':'Ход работы',
        '/resources':'Ресурсы','/skills':'Навыки и MCP','/schedule':'Расписание','/schedule history':'Расписание'}[command];
      if(tab||name){
        const dialog=page.getByRole('dialog',{name:tab?'Детали задачи':name,exact:true});
        await expect(dialog).toBeVisible();
        if(command==='/inspect')await expect(dialog).toContainText('пока нет запросов');
        if(command==='/progress')await expect(dialog).toContainText('Пока нет задач');
        if(command==='/evidence')await expect(dialog).toContainText('Пока нет задач');
        if(tab){
          await expect(dialog.getByRole('button',{name:tab,exact:true})).toHaveAttribute('aria-pressed','true');
          await expect(dialog).toContainText('Пока нет задач');
        }
        await fits();
        await page.keyboard.press('Escape');
        await expect(dialog).toHaveCount(0);
      }else await expect(page.locator('.accepted').last()).toHaveText(command);
      await ready();
      await fits();
      await expect(page.getByLabel('Задача',{exact:true})).toBeInViewport();
      await expect(page.getByLabel('Отправить',{exact:true})).toBeInViewport({ratio:0.99});
    }
    await page.reload();
    await ready();
    // Both memory dialogs are read-only and leave the last command untouched.
    await expect(page.locator('.accepted').last()).toHaveText('/memory status');
    await fits();
    expect(generations).toBe(0);
    expect(errors).toEqual([]);
  });
});
