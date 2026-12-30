import {test,expect} from '@playwright/test';
import {assertPinnedClose,withLocalModel} from './test-model.js';

test('only direct HTTPS needs a public name, even after switching modes',async({page},info)=>{
  await withLocalModel(page,info,()=>{},async({ready})=>{
    const sent=[];
    await page.route('**/api/relay',route=>{
      const body=route.request().postDataJSON();
      if(body.op==='install')sent.push(body.config);
      return route.fulfill({json:{services:[],fingerprint:'test',installed:true}});
    });
    page.on('dialog',d=>d.accept());
    for(const [language,add] of [['ru','Добавить Relay'],['en','Add Relay']]){
      await page.setViewportSize({width:1366,height:900});
      if(language==='en'){
        await page.evaluate(()=>localStorage.setItem('zero.appearance.v1',JSON.stringify({language:'en'})));
        await page.reload();
      }
      await page.getByRole('button',{name:'Relay',exact:true}).click();
      const d=page.getByRole('dialog',{name:'Relay',exact:true});
      await d.getByRole('button',{name:add,exact:true}).click();
      const f=page.getByRole('dialog',{name:add,exact:true});
      const field=k=>f.locator('[name='+k+']');
      await expect(field('listen')).toHaveValue('0.0.0.0:8787');
      await expect(field('url')).toBeHidden();
      await expect(field('url')).toBeDisabled();
      await expect(f.locator('[name=cert],[name=private_key]')).toHaveCount(0);
      await expect(f).toContainText('Traefik');
      await page.setViewportSize({width:360,height:800});
      await assertPinnedClose(f,{requireScroll:true});
      await field('listen').fill('0.0.0.0:8788');
      await field('mode').selectOption('tls');
      await expect(field('listen')).toHaveValue('0.0.0.0:8443');
      await expect(f).toContainText('443');
      await field('alias').fill('office');
      await field('address').fill('192.0.2.10:22');
      await field('login').fill('relay');
      await field('pass').fill('test'+'-only');
      await field('url').fill('relay.example.org:8443');
      await f.locator('button.primary').click();
      await expect(f.getByRole('status')).not.toBeEmpty();
      await field('url').fill('relay.example.org');
      if(language==='ru'){
        await field('mode').selectOption('proxy');
        await expect(field('url')).toBeHidden();
        await expect(field('listen')).toHaveValue('0.0.0.0:8788');
      }
      expect(await f.evaluate(el=>el.scrollWidth<=el.clientWidth+1)).toBe(true);
      await f.locator('button.primary').click();
      await expect(f).toBeHidden();
      await page.keyboard.press('Escape');
    }
    expect(sent).toEqual([
      {alias:'office',listen:'0.0.0.0:8788',behind_proxy:true},
      {alias:'office',listen:'0.0.0.0:8443',behind_proxy:false,url:'https://relay.example.org'}
    ]);
    await page.evaluate(()=>localStorage.setItem('zero.appearance.v1',JSON.stringify({language:'ru'})));
    await page.reload();
    await ready();
  });
});

test('upgrade an existing service without requesting deletion or another registration', async({page},info)=>{
  await withLocalModel(page,info,()=>{},async()=>{
    let calls=[];
    const service={id:'legacy',alias:'office',online:true,operators:false,ssh:'192.0.2.10:22',clients:[]};
    await page.route('**/api/relay',route=>{
      const body=route.request().postDataJSON();
      if(body.op!=='status')calls.push([body.op,body.id]);
      if(body.op==='upgrade')service.operators=true;
      return route.fulfill({json:{services:[service],fingerprint:'test',upgraded:true}});
    });
    page.on('dialog',d=>d.accept());
    await page.getByRole('button',{name:'Relay',exact:true}).click();
    const d=page.getByRole('dialog',{name:'Relay',exact:true});
    await d.getByRole('button',{name:'Обновить службу',exact:true}).click();
    const f=page.getByRole('dialog',{name:'Обновить службу Relay',exact:true});
    await expect(f.locator('[name=address]')).toHaveValue(service.ssh);
    await f.locator('[name=login]').fill('relay');
    await f.locator('[name=pass]').fill('test'+'-only');
    await f.locator('button.primary').click();
    await expect(f).toHaveCount(0);
    await expect(d).toContainText('Подключение узлов через Relay доступно');
    // Operator support is a capability, not a check for later Relay releases.
    await d.getByRole('button',{name:'Обновить службу',exact:true}).click();
    await expect(f.locator('[name=address]')).toHaveValue(service.ssh);
    await f.getByRole('button',{name:'Отмена',exact:true}).click();
    await expect(f).toHaveCount(0);
    expect(calls).toEqual([['preview',undefined],['upgrade','legacy']]);
    await page.keyboard.press('Escape');
    await expect(d).toHaveCount(0);
  });
});
