import {test,expect} from '@playwright/test';
import {withLocalModel} from './test-model.js';

test('node dialog adapts to narrow screens, long names, tags and project controls',async({page},info)=>{
  test.setTimeout(50000);
  await withLocalModel(page,info,()=>{},async()=>{
    const now=1500000000;
    const node=(name,seen,enabled,tags)=>({
      name,last_seen:now-seen,assigned:enabled,enabled,trusted:true,
      details:{tags,inventory:{platform:'debian',recipes:{},listeners:enabled,security_updates:false}}
    });
    const nodes=[node('node-f19a731b',1620,false,['photos','local'])];
    await page.route('**/api/operators',route=>route.fulfill({json:{
      controller_version:[0,10,0],nodes,total:nodes.length,limit:50,offset:0,now,listen:'0.0.0.0:7744'
    }}));
    const button=(box,name)=>box.getByRole('button',{name,exact:true});
    await button(page,'Оператор').click();
    const d=page.locator('dialog.operators');
    await expect(d.locator('.node-title')).toContainText('node-f19a731b');
    await expect(d.locator('.node-access')).toContainText('обновите bfg на узле');
    const fits=async locator=>{
      const clipped=await locator.evaluate(box=>[box,...box.querySelectorAll('button,label,li,input,.prefs-actions')].filter(el=>el.clientWidth>0&&el.scrollWidth>el.clientWidth+1).map(el=>el.className||el.tagName));
      expect(clipped).toEqual([]);
    };
    for(const [width,height] of [[1440,900],[760,810],[390,844],[320,568],[844,390]]){
      await page.setViewportSize({width,height});
      await fits(d);
      await expect(d.locator('.node-title')).toHaveCSS('min-width','0px');
      if(width===1440||width===390||width===760)await d.screenshot({path:info.outputPath('dialog-'+width+'.png')});
    }
    nodes.push(node('db-archive-'.padEnd(48,'w'),0,true,['production','k'.repeat(48)]));
    Object.assign(nodes[1].details.inventory,{version:[0,9,1],self_update:true});
    await button(d,'Обновить').click();
    await expect(d.locator('li')).toHaveCount(2);
    await expect(d.locator('li').last()).toContainText('bfg 0.9.1');
    await expect(d.locator('li').last()).toContainText('Обновление при простое · 0.10.0');
    await page.evaluate(()=>document.documentElement.dataset.theme='dark');
    for(const width of [320,390,540,680,720,768,1024]){
      await page.setViewportSize({width,height:800});
      await fits(d);
    }
    await d.screenshot({path:info.outputPath('dark.png')});
    await page.setViewportSize({width:320,height:550});
    await button(d,'Отозвать').last().click();
    await expect(button(d,'Отмена')).toBeFocused();
    await fits(d);
    await button(d,'Отмена').click();
    await expect(button(d,'Установить по SSH')).toBeHidden();
    await button(d,'Добавить узел').click();
    await expect(d.getByLabel('Имя нового узла')).toBeFocused();
    await fits(d);
    await button(d,'Установить по SSH').click();
    const ssh=page.locator('dialog.ssh-install');
    await fits(ssh);
    await button(ssh,'Ключ').click();
    await fits(ssh);
    await page.keyboard.press('Escape');
    await button(d,'Групповое задание').click();
    await expect(button(d,'Показать')).toBeVisible();
    await fits(d);
    await page.keyboard.press('Escape');
    await expect(d).toHaveCount(0);
  });
});
