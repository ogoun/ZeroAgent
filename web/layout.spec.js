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
test('mode help and sidebar work before the first approval',async({page},info)=>{
  // The trust step in the usual fixture loads the confirmation panel's stylesheet.
  await page.setViewportSize({width:1440,height:900});
  await withLocalModel(page,info,()=>{},async()=>{
    const tools=page.locator('.composer .tools');
    const help=tools.locator('.mode button');
    await expect(help).toBeVisible();
    for(const [width,height] of [...screens,[520,740],[521,740]]){
      await page.setViewportSize({width,height});
      await fits(page);
      if([320,768,1440].includes(width))await page.locator('.composer').screenshot({path:info.outputPath('start-'+width+'.png')});
      const mode=await tools.locator('select').boundingBox();
      const hint=await help.boundingBox();
      const model=await tools.locator('.model').boundingBox();
      expect(hint.x).toBeGreaterThanOrEqual(mode.x+mode.width);
      expect(hint.x+hint.width).toBeLessThanOrEqual(model.x);
      expect(hint.width).toBeGreaterThanOrEqual(44);
      expect(mode.width).toBeGreaterThanOrEqual(130);
      for(const icon of await tools.locator('.attach svg').all()){
        const centerOffset=await icon.evaluate(el=>{
          const svg=el.getBoundingClientRect(),button=el.parentElement.getBoundingClientRect();
          return (svg.left+svg.right-button.left-button.right)/2;
        });
        expect(Math.abs(centerOffset)).toBeLessThan(1);
      }
      expect(Math.abs(hint.y-mode.y)).toBeLessThan(1);
      expect(Math.abs(model.y-mode.y)).toBeLessThan(1);
      const send=await tools.locator('.submit').boundingBox();
      if((await page.locator('.composer').boundingBox()).width>490)
        expect(Math.abs(send.y-mode.y)).toBeLessThan(1);
      else expect(send.y).toBeGreaterThanOrEqual(mode.y+mode.height);
    }
    await page.setViewportSize({width:1440,height:900});
    const group=page.locator('nav h3[aria-expanded]').first();
    const item=page.locator('nav h3[aria-expanded] + button').first();
    await expect(item).toBeVisible();
    await group.click();
    await expect(item).toBeHidden();
    await page.evaluate(()=>{ document.cookie='bfg_appearance_v1=en.dark; Path=/; SameSite=Strict'; });
    await page.reload();
    await expect(page.locator('html')).toHaveAttribute('lang','en');
    await expect(group).toHaveAttribute('aria-expanded','false');
    await expect(item).toBeHidden();
    await group.click();
    await expect(item).toBeVisible();
    await page.setViewportSize({width:320,height:660});
    await fits(page);
    await help.click();
    await expect(page.locator('dialog[open]')).toBeVisible();
    await page.keyboard.press('Escape');
    await page.evaluate(()=>{ document.cookie='bfg_appearance_v1=ru.system; Path=/; SameSite=Strict'; });
    await page.reload();
    await expect(help).toBeVisible();
  },{trusted:null});
});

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
