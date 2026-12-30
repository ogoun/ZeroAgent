import {test,expect} from '@playwright/test';
import {assertPinnedClose,withLocalModel} from './test-model.js';

test('a live worker can have an outstanding or unknown result',async({page},info)=>{
  await withLocalModel(page,info,()=>{},async({ready})=>{
    const now=1500000000;
    const details={tags:[],inventory:{platform:'debian',recipes:{},version:[1,0,0]}};
    await page.route('**/api/operators',route=>{
      const sorted=route.request().postDataJSON().view?.sort==='attention';
      const job={id:42,state:sorted?'unknown':'issued',result_at:sorted?now:null};
      const nodes=[{name:'photos',last_seen:now,details,job}];
      return route.fulfill({json:{controller_version:[1,0,0],nodes,total:1,limit:50,offset:0,now,listen:'0.0.0.0:7744'}});
    });
    for(const [language,menu,online,issued,unknown] of [
      ['ru','Узлы','На связи','Задание #42 · Ожидаем результат','Исход неизвестен'],
      ['en','Nodes','Online','Task #42 · Awaiting result','Outcome unknown']
    ]){
      await page.setViewportSize({width:1440,height:900});
      if(language==='en'){
        await page.evaluate(()=>localStorage.setItem('zero.appearance.v1',JSON.stringify({language:'en'})));
        await page.reload();
      }
      await page.getByRole('button',{name:menu,exact:true}).click();
      const d=page.locator('dialog.operators');
      await expect(d.locator('.node-job')).toHaveText(issued);
      await d.locator('select').filter({has:page.locator('option[value=attention]')}).selectOption('attention');
      await expect(d.locator('.node-job')).toContainText(unknown);
      await expect(d.locator('.node-state')).toHaveText(online);
      await page.setViewportSize({width:360,height:800});
      expect(await d.evaluate(el=>el.scrollWidth<=el.clientWidth+1)).toBe(true);
      await d.locator('.node-job').scrollIntoViewIfNeeded();
      await expect(d.locator('.node-job')).toBeInViewport({ratio:1});
      await d.screenshot({path:info.outputPath(language+'-job.png')});
      await page.keyboard.press('Escape');
    }
    await page.evaluate(()=>localStorage.setItem('zero.appearance.v1',JSON.stringify({language:'ru'})));
    await page.reload();
    await ready();
  });
});

test('service paths show the application components and incomplete evidence on a phone',async({page},info)=>{
  await page.setViewportSize({width:360,height:800});
  await withLocalModel(page,info,()=>{},async()=>{
    const now=1500000000;
    const details={tags:['photos'],inventory:{platform:'debian',recipes:{},services:true,service_paths:true,version:[1,0,0]}};
    const nodes=[{name:'photos',last_seen:now,details}];
    const history=[{
      at:now,job:{id:5,kind:{service_paths:'photos'}},
      report:{service_paths:{partial:true,units:[
        {unit:'photos-web',directories:{MEDIA_ROOT:'/mnt/photos',WorkingDirectory:'/opt/photos/app'}},
        {unit:'photos-ml',directories:{CACHE_DIRECTORY:'/var/cache/photos'}}
      ]}}
    }];
    await page.route('**/api/operators',route=>route.fulfill({json:
      route.request().postDataJSON().op?.action==='tasks'
        ?{history,details,schedules:[],added:[],removed:[]}
        :{controller_version:[1,0,0],nodes,total:1,limit:50,offset:0,now,listen:'0.0.0.0:7744'}
    }));
    const menu=page.getByLabel('Меню',{exact:true});
    if(await menu.isVisible())await menu.click();
    await page.getByRole('button',{name:'Узлы',exact:true}).click();
    const d=page.locator('dialog.operators');
    await expect(d.locator('.node-access')).toContainText('Каталоги служб');
    await d.getByRole('button',{name:'Задания',exact:true}).click();
    for (const token of ['photos-web','MEDIA_ROOT · /mnt/photos','photos-ml','CACHE_DIRECTORY · /var/cache/photos','Часть путей недоступна'])
      await expect(d).toContainText(token);
    expect(await d.evaluate(el=>el.scrollWidth<=el.clientWidth+1)).toBe(true);
    await page.keyboard.press('Escape');
  });
});

test('node dialog adapts to narrow screens, long names, tags and project controls',async({page},info)=>{
  test.setTimeout(50000);
  await withLocalModel(page,info,()=>{},async()=>{
    const now=1500000000;
    const node=(name,seen,enabled,tags)=>({
      name,last_seen:now-seen,assigned:enabled,enabled,trusted:true,address:'2001:db8:abcd:1234:abcd:1234:abcd:1234',
      details:{tags,inventory:{platform:'debian',recipes:{},listeners:enabled,security_updates:false}}
    });
    const nodes=[node('node-f19a731b',1620,false,['photos','local'])];
    await page.route('**/api/operators',route=>route.fulfill({json:{
      controller_version:[0,10,0],nodes,total:nodes.length,limit:50,offset:0,now,listen:'0.0.0.0:7744'
    }}));
    const button=(box,name)=>box.getByRole('button',{name,exact:true});
    await button(page,'Узлы').click();
    const d=page.locator('dialog.operators');
    await expect(d.locator('.node-title')).toContainText('node-f19a731b');
    await expect(d.locator('.node-ip')).toContainText(nodes[0].address);
    await expect(d.locator('.node-access')).toContainText('обновите bfg на узле');
    const fits=async locator=>{
      const clipped=await locator.evaluate(box=>[box,...box.querySelectorAll('button,label,li,input,.prefs-actions')].filter(el=>el.clientWidth>0&&el.scrollWidth>el.clientWidth+1).map(el=>el.className||el.tagName));
      expect(clipped).toEqual([]);
    };
    for(const [width,height] of [[1440,900],[760,810],[390,844],[320,568],[844,390]]){
      await page.setViewportSize({width,height});
      await fits(d);
      await expect(d.locator('.node-title')).toHaveCSS('min-width','0px');
      const title=await d.locator('.node-title').boundingBox();
      const ip=await d.locator('.node-ip span').boundingBox();
      expect(ip.x-title.x).toBeLessThan(40);
      const check=await d.locator('.directory-check').boundingBox();
      expect(title.x).toBeGreaterThan(check.x+check.width);
      expect(title.width).toBeGreaterThan(170);
      if(width>850)expect((await d.locator('.directory-filters').boundingBox()).height).toBeLessThan(60);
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
    await assertPinnedClose(d,{requireScroll:true});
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
    await assertPinnedClose(ssh,{requireScroll:true});
    await page.keyboard.press('Escape');
    await button(d,'Групповое задание').click();
    await expect(button(d,'Показать')).toBeVisible();
    await fits(d);
    await page.keyboard.press('Escape');
    await expect(d).toHaveCount(0);
  });
});

test('node chat preserves the draft and only actual alerts reach the composer',async({page},info)=>{
  let calls=0;
  await withLocalModel(page,info,()=>{calls++},async({ready})=>{
    const language=async language=>{
      await page.evaluate(language=>localStorage.setItem('zero.appearance.v1',JSON.stringify({language})),language);
      await page.reload();
      await expect(page.locator('html')).toHaveAttribute('lang',language);
    };
    await language('en');
    const now=1500000000;
    const nodes=[{name:'photos',last_seen:now,details:{tags:[],inventory:{platform:'debian',recipes:{},listeners:true}}}];
    await page.route('**/api/operators',route=>route.fulfill({json:{
      nodes,total:1,limit:50,offset:0,now,listen:'0.0.0.0:7744'
    }}));
    let reasons=['baseline'];
    await page.route('**/api/operator-alerts',route=>route.fulfill({json:{photos:reasons}}));
    const refresh=async()=>{
      const response=page.waitForResponse(r=>r.url().endsWith('/api/operator-alerts'));
      await page.evaluate(()=>document.dispatchEvent(new Event('visibilitychange')));
      await response;
    };
    const field=page.getByLabel('Task',{exact:true});
    await field.fill('show filesystem usage');
    const warnings=page.locator('.workspace > footer > button [role=alert]');
    // The test profile has no registry until the owner opens the node list.
    await page.getByRole('button',{name:'Nodes',exact:true}).click();
    await page.getByRole('button',{name:'Open chat',exact:true}).click();
    await page.waitForFunction(()=>!!window.operatorAlerts);
    await refresh();
    await expect(warnings).toHaveCount(0);
    await expect(field).toBeFocused();
    await expect(field).toHaveValue('On node photos show filesystem usage');
    await expect(page.getByRole('button',{name:'Send',exact:true})).toBeEnabled();
    expect(calls).toBe(0);
    reasons=['ports_changed','scheduled_failed'];
    await refresh();
    await expect(warnings).toContainText('photos');
    await expect(warnings).toContainText('scheduled task failed');
    await expect(field).toBeFocused();
    await warnings.click();
    await expect(page.locator('dialog.operators')).toBeVisible();
    await page.keyboard.press('Escape');
    reasons=[];
    await refresh();
    await expect(warnings).toHaveCount(0);
    expect(calls).toBe(0);
    await language('ru');
    await ready();
  });
});

test('a reboot notification opens the right card, clears on a fresh check and can be dismissed per update',async({page},info)=>{
  let calls=0;
  await withLocalModel(page,info,()=>{calls++},async()=>{
    const now=1500000000;
    const name='lab-02',binding='pin-for-lab-02',actions=[];
    const details={tags:['photos'],inventory:{platform:'debian',recipes:{},console:'confirm',version:[0,0,1]}};
    const reboot={id:17,at:now-600,status:'required',dismissed:false};
    const node={name,binding,last_seen:now,details,reboot};
    const visible=()=>!reboot.dismissed&&reboot.status!=='clear';
    await page.route('**/api/operator-alerts',route=>route.fulfill({json:visible()?{[name]:['reboot']}:{}}));
    await page.route('**/api/operators',route=>{
      const {op,query}=route.request().postDataJSON();
      actions.push({op,query});
      if(op.action==='dismiss_reboot')reboot.dismissed=true;
      if(op.action==='tasks')return route.fulfill({json:{
        details,reboot,schedules:[],added:[],removed:[],
        history:[{at:reboot.at,job:{kind:'package_updates',id:17},report:{updated:{installed:63,remaining:0,reboot:true}}}]
      }});
      return route.fulfill({json:{nodes:[node],total:1,limit:50,offset:0,now,listen:'0.0.0.0:7744'}});
    });
    const button=(box,name)=>box.getByRole('button',{name,exact:true});
    const banner=page.locator('.workspace > footer > button [role=alert]');
    const dialog=page.locator('dialog.operators');
    const card=dialog.locator('.node-reboot');
    const refresh=async()=>{
      const next=page.waitForResponse(r=>r.url().endsWith('/api/operator-alerts'));
      await page.evaluate(()=>document.dispatchEvent(new Event('visibilitychange')));
      await next;
    };
    await button(page,'Узлы').click();
    await expect(card).toContainText('Обновление №17');
    await page.keyboard.press('Escape');
    await expect(banner).toContainText(name);
    await page.setViewportSize({width:360,height:720});
    await banner.click();
    await expect(card).toContainText('Система запрашивает перезагрузку');
    await expect(button(card,'Скрыть уведомление')).toBeInViewport();
    expect(actions.at(-1).query).toBe(name);
    expect(await dialog.evaluate(el=>el.scrollWidth<=el.clientWidth+1)).toBe(true);
    await dialog.screenshot({path:info.outputPath('reboot.png')});
    reboot.status='clear';
    await refresh();
    await expect(banner).toHaveCount(0);
    await expect(card).toHaveCount(0);
    await button(dialog,'Задания').click();
    await expect(dialog).toContainText('Перезагрузка больше не требуется');
    await page.keyboard.press('Escape');
    reboot.id=23;reboot.status='unknown';
    await refresh();
    await banner.click();
    await expect(card).toContainText('Не удалось проверить');
    await button(card,'Скрыть уведомление').click();
    await expect(card).toHaveCount(0);
    await expect(banner).toHaveCount(0);
    expect(actions.filter(a=>a.op.action!=='list'&&a.op.action!=='tasks').map(a=>a.op))
      .toEqual([{action:'dismiss_reboot',name,binding,update:23}]);
    expect(calls).toBe(0);
    await page.keyboard.press('Escape');
  });
});

test('English directory keeps a multi-page selection and names the scope of automatic approvals',async({page},info)=>{
  await withLocalModel(page,info,()=>{},async()=>{
    await page.evaluate(()=>localStorage.setItem('zero.appearance.v1',JSON.stringify({language:'en'})));
    await page.reload();
    await expect(page.locator('html')).toHaveAttribute('lang','en');
    const names=['server-a','server-b'];
    const now=1500000000;
    await page.route('**/api/operators',route=>{
      const {offset=0}=route.request().postDataJSON();
      const details={tags:['web'],inventory:{platform:'ubuntu',recipes:{},console:'confirm'}};
      const nodes=[{name:names[offset],last_seen:now,details,trusted:true}];
      return route.fulfill({json:{total:2,all:2,nodes,limit:1,offset,now,revision:'same',matches:names,listen:'0.0.0.0:7744'}});
    });
    const button=(box,name)=>box.getByRole('button',{name,exact:true});
    await button(page,'Nodes').click();
    const d=page.locator('dialog.operators');
    await d.getByLabel('Select node server-a').check();
    await button(d,'Next').click();
    await d.getByLabel('Select node server-b').check();
    await button(d,'Node approval mode').click();
    await expect(d).toContainText('server-a, server-b');
    await expect(d.locator('.directory-warning')).toBeHidden();
    await d.getByLabel('Node mode').selectOption('auto');
    await expect(d.locator('.directory-warning')).toContainText('all connected projects');
    await expect(d).not.toContainText(/[а-яё]/i);
    await page.setViewportSize({width:360,height:720});
    expect(await d.evaluate(e=>e.scrollWidth<=e.clientWidth)).toBe(true);
    await d.screenshot({path:info.outputPath('mode-en.png')});
    await button(d,'Cancel').click();
    await expect(d.getByLabel('Select node server-b')).toBeChecked();
    await button(d,'Clear selection · 2').click();
    await expect(d.getByLabel('Select node server-b')).not.toBeChecked();
    await page.keyboard.press('Escape');
    await page.evaluate(()=>localStorage.setItem('zero.appearance.v1',JSON.stringify({language:'ru'})));
    await page.reload();
    await expect(page.getByLabel('Задача',{exact:true})).toBeVisible();
  },{trusted:null});
});
