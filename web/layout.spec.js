import {test,expect} from '@playwright/test';
import {withLocalModel} from './test-model.js';

const screens = [[320,660],[344,660],[375,780],[412,844],[712,660],[768,1024],[820,740],[1024,760],[1440,900]];
async function fits(page) {
  await expect.poll(()=>page.evaluate(()=>{
    const problems=[];
    for(const el of document.querySelectorAll('html,.workspace>header,.workspace>footer,.composer,.tools,.controls,dialog[open],.tools button:not(.model),.controls button')){
      if(el.scrollWidth>el.clientWidth+1)problems.push(el.className||el.tagName);
    }
    return problems;
  })).toEqual([]);
}
for(const touch of [true,false]){
  test.describe(touch?'touch surfaces':'desktop surfaces',()=>{
    test.use({hasTouch:touch,isMobile:touch});
    test('active tasks keep options paired and visible on resize',async({page},info)=>{
      test.setTimeout(80000);
      await page.setViewportSize({width:1280,height:840});
      const requests=[];
      await withLocalModel(page,info,(_,res)=>{requests.push(res)},async({ready})=>{
        await page.locator('.tools select').selectOption('unattended');
        await expect(page.locator('.tools select')).toHaveValue('unattended');
        await ready();
        for(const [width,height] of screens){
          await page.setViewportSize({width,height});
          await fits(page);
        }
        await page.locator('.composer textarea').fill('Проверь данные проекта');
        await page.locator('.submit').click();
        await expect.poll(()=>requests.length,{timeout:15000}).toBe(1);
        await expect(page.locator('.tools.steering select')).toHaveValue('unattended');
        for(const [width,height] of screens){
          await page.setViewportSize({width,height});
          await fits(page);
          const tools=page.locator('.tools.steering');
          const boxes=await tools.locator(':scope > .mode,:scope > label,:scope > button').evaluateAll(nodes=>nodes.map(el=>el.getBoundingClientRect()));
          expect(boxes).toHaveLength(4);
          const [mode,plan,queue,send]=boxes;
          const help=tools.locator('.mode button');
          await expect(help).toBeInViewport({ratio:0.99});
          const selector=await tools.locator('select').boundingBox();
          expect(selector.width).toBeGreaterThanOrEqual(130);
          const hint=await help.boundingBox();
          expect(hint.width).toBeGreaterThanOrEqual(44);
          expect(hint.x).toBeGreaterThanOrEqual(selector.x+selector.width-1);
          expect(hint.x+hint.width).toBeLessThanOrEqual(plan.left+1);
          expect(Math.abs(mode.top+mode.height/2-plan.top-plan.height/2)).toBeLessThan(2);
          expect(Math.abs(queue.top-send.top)).toBeLessThan(1);
          expect(send.bottom).toBeLessThanOrEqual(height);
          expect(mode.width).toBeGreaterThanOrEqual(130);
          if(touch)for(const box of boxes)expect(box.height).toBeGreaterThanOrEqual(44);
          if([344,712,820,1440].includes(width))await page.screenshot({path:info.outputPath('run-'+width+'.png')});
          await tools.locator('label input').check();
          await fits(page);
          await tools.locator('label input').uncheck();
        }
        for(const [key,name] of Object.entries({settings:'Настройки',nodes:'Узлы',relay:'Relay',files:'Файлы'})){
          await page.locator('aside').getByRole('button',{name,exact:true}).click();
          const panel=page.locator('dialog[open]').last();
          await expect(panel).toBeVisible();
          for(const [width,height] of [[344,660],[768,1024],[1440,900]]){
            await page.setViewportSize({width,height});
            await fits(page);
            await page.screenshot({path:info.outputPath(key+'-'+width+'.png')});
          }
          await page.keyboard.press('Escape');
          await expect(panel).toHaveCount(0);
        }
        const res=requests[0];
        res.writeHead(200,{'Content-Type':'text/event-stream'});
        for(const [delta,finish_reason] of [[{role:'assistant',content:'готово'},null],[{},'stop']])
          res.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
        res.end('data: [DONE]\n\n');
        await ready();
        await page.evaluate(()=>{ document.cookie='bfg_appearance_v1=en.dark; Path=/; SameSite=Strict'; });
        await page.reload();
        await expect(page.locator('html')).toHaveAttribute('lang','en');
        await expect(page.locator('html')).toHaveAttribute('data-theme','dark');
        const composer=page.locator('.tools select');
        await expect(composer).toBeVisible();
        for(const [width,height] of [[667,375],[844,390],[1024,768],[1440,900]]){
          await page.setViewportSize({width,height});
          await fits(page);
          await expect(composer).toBeInViewport({ratio:0.99});
          if(width===667)await page.screenshot({path:info.outputPath('landscape-en.png')});
        }
        await page.evaluate(()=>{ document.cookie='bfg_appearance_v1=ru.system; Path=/; SameSite=Strict'; });
        await page.reload();
        await ready();
      });
    });
  });
}
