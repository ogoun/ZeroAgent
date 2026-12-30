import {test,expect} from '@playwright/test';
import {withLocalModel} from './test-model.js';

test('restore a pinned draft and composer separately without sending after reload',async({page},info)=>{
  let calls=0;
  await withLocalModel(page,info,()=>{calls++;throw Error('unexpected model call')},async({ready})=>{
    const input=page.locator('.composer textarea');
    await input.fill('Первая часть');
    await input.press('Control+s');
    await expect(input).toHaveValue('');
    await input.fill('Вторая часть');
    const stored=()=>page.evaluate(()=>Object.keys(localStorage).filter(k=>k.startsWith('bfg.text.v1.')).map(k=>localStorage.getItem(k)).join(''));
    await expect.poll(stored).toContain('Вторая часть');
    await page.reload();await ready();
    await expect(input).toHaveValue('Вторая часть');
    await expect(page.locator('.drafts')).toContainText('Первая часть');
    await page.getByText('Первая часть',{exact:true}).click();
    await expect(input).toHaveValue('Первая часть');
    for(const width of [360,390,768]){
      await page.setViewportSize({width,height:520});
      await expect(input).toBeVisible();
      expect(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth)).toBeTruthy();
    }
    await page.locator('.info button[aria-pressed]').click();
    expect(await stored()).not.toContain('Первая часть');
    await page.reload();await ready();
    await expect(input).toHaveValue('');
    await expect(page.locator('.drafts')).toHaveCount(0);
    expect(calls).toBe(0);
  });
});

test('Relay draft storage is tab-only and private mode omits text from upgrade handoff',async({page},info)=>{
  await withLocalModel(page,info,()=>{throw Error('unexpected inference')},async({ready})=>{
    await ready();
    const result=await page.evaluate(()=>{
      let room='room-one';
      const open=agent=>window.projectNav.draftStore(true,agent,()=>room);
      const store=open('agent-one'),second=open('agent-two');
      store.save('A',false,2,'first text','general',[],true);
      const otherAgent=second.read();
      room='room-two';
      const otherRoom=store.read();
      store.save('B',false,3,'second text','',[],false);
      room='room-one';
      const stored=open('agent-one').read();
      const local=Object.keys(localStorage).some(k=>k.startsWith('bfg.text.v1.'));
      store.toggle(false);
      const pending=store.handoff('private text',[{text:'pending'}],{draft:'general'},new Map());
      const after=store.read();
      room='room-two';
      return {local,stored,isolated:!otherRoom&&!otherAgent,cleared:!after&&!store.read(),pending};
    });
    expect(result.stored).toMatchObject({draft:'first text',other:'general',attached:true,saved:[]});
    expect(result).toMatchObject({local:false,isolated:true,cleared:true});
    expect(result.pending).toEqual({room:'room-one',draft:'',drafts:[]});
  });
});

test('offline preflight keeps the request editable without retrying',async({page},info)=>{
  let calls=0, down=true;
  await withLocalModel(page,info,()=>{calls++;throw Error('unexpected inference')},async({ready})=>{
    await page.setViewportSize({width:390,height:750});
    await page.getByRole('button',{name:'Какие разрешения действуют'}).click();
    const policy=page.getByRole('dialog',{name:'Какие разрешения действуют'});
    await expect(policy).toContainText('Для следующей задачи');
    await expect(policy).toContainText('По умолчанию в проекте');
    await page.keyboard.press('Escape');
    await expect(policy).toHaveCount(0);
    const input=page.locator('.composer textarea');
    const request='Расскажи о формате CSV';
    await input.fill(request);await input.press('Enter');
    await expect(page.locator('.badge')).toHaveText('Модель недоступна',{timeout:25000});
    const check=page.getByRole('button',{name:'Проверить снова'});
    await check.click();
    await expect(page.getByText('Модель ещё недоступна.')).toBeVisible({timeout:20000});
    down=false;
    await check.click();
    await expect(page.getByText('Модель снова доступна. Запрос не отправлен.')).toBeVisible({timeout:20000});
    await ready();
    await page.getByRole('button',{name:'Вернуть запрос'}).click();
    await expect(input).toHaveValue(request);
    expect(calls).toBe(0);
  },{offline:()=>down});
});
