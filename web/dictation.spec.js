import {test,expect} from '@playwright/test';
import {withLocalModel} from './test-model.js';

function controls(page){
  const button=name=>page.getByRole('button',{name,exact:true});
  const dialog=page.getByRole('dialog',{name:'Диктовка'});
  return {open:button('Диктовка'),close:button('Закрыть диктовку'),start:button('Начать'),stop:button('Остановить'),
    insert:button('Вставить в задачу'),draft:page.getByLabel('Задача',{exact:true}),dialog,
    preview:dialog.getByLabel('Распознанный текст'),lang:dialog.getByLabel('Язык речи'),status:dialog.getByRole('status')};
}
const offline=(_,res)=>res.writeHead(500).end();
async function fake(page){
  await page.addInitScript(()=>{
    window.voice={checks:[],started:[],aborted:0,capability:'available'};
    class LocalSpeech {
      static install(opts){
        voice.installed=opts;
        voice.capability='available';
        return Promise.resolve(true);
      }
      static available(opts){
        voice.checks.push(opts);
        if(voice.capability==='pending')return new Promise(resolve=>voice.complete=resolve);
        return Promise.resolve(voice.capability);
      }
      get processLocally(){return this.local===true&&!voice.refuse}
      set processLocally(value){this.local=value}
      start(){
        voice.started.push([this.lang,this.processLocally]);
        voice.rec=this;
      }
      result(text,final=true){
        const result=Object.assign([{transcript:text}],{isFinal:final});
        this.onresult({resultIndex:0,results:[result]});
      }
      abort(){voice.aborted++;this.onend()}
      stop(){this.onend()}
    }
    Object.defineProperty(window,'SpeechRecognition',{value:LocalSpeech,configurable:true});
    Object.defineProperty(window,'webkitSpeechRecognition',{value:undefined,configurable:true});
  });
}

test('dictation inserts a reviewed draft only, keeps the keyboard and works at 390 px',async({page},info)=>{
  await fake(page);
  let calls=0;
  const posted=[],errors=[];
  page.on('pageerror',err=>errors.push(err.message));
  page.on('request',req=>{if(req.method()==='POST')posted.push(req.postData()||'')});
  await withLocalModel(page,info,(_,res)=>{calls++;res.end()},async()=>{
    await page.setViewportSize({width:390,height:844});
    const {open,start,stop,insert,draft,dialog,preview,lang,status,close}=controls(page);
    await draft.fill('Проверь проект.');
    await expect(open).toBeInViewport();
    await expect(page.getByLabel('Отправить',{exact:true})).toBeInViewport();
    await expect(page.locator('script[src="/dictation.js"]')).toHaveCount(0);
    await open.click();
    await expect(start).toBeEnabled();
    expect(await page.evaluate(()=>voice.started)).toEqual([]);
    expect(await page.evaluate(()=>voice.checks)).toEqual([{langs:['ru-RU'],processLocally:true}]);
    await start.click();
    await expect(lang).toBeDisabled();
    await expect(insert).toBeDisabled();
    await page.evaluate(()=>voice.rec.result('не добавлять',false));
    await expect(preview).toHaveValue('');
    await page.evaluate(()=>voice.rec.result('Контрольный фрагмент.'));
    await stop.click();
    await expect(preview).toHaveValue('Контрольный фрагмент.');
    await lang.selectOption('en-US');
    await start.click();
    await page.evaluate(()=>{voice.rec.result('Example.');voice.rec.onend()});
    expect(await page.evaluate(()=>voice.started)).toEqual([['ru-RU',true],['en-US',true]]);
    await expect(preview).toHaveValue('Контрольный фрагмент. Example.');
    await dialog.screenshot({path:info.outputPath('dictation.png')});
    await preview.fill('/exit');
    await insert.click();
    await expect(status).toContainText('без команд');
    await preview.fill(' @file');
    await insert.click();
    await expect(draft).toHaveValue('Проверь проект.');
    await preview.fill('Контрольный фрагмент. Исправлено.');
    await insert.click();
    await expect(dialog).toHaveCount(0);
    await expect(draft).toHaveValue('Проверь проект.\nКонтрольный фрагмент. Исправлено.');
    await expect(draft).toBeFocused();
    expect(posted.some(s=>s.includes('Контрольный'))).toBeFalsy();
    expect(calls).toBe(0);
    await open.click();
    await expect(preview).toHaveValue('');
    await close.click();
    expect(errors).toEqual([]);
  });
});

test('dictation never falls back to remote recognition or starts after a stale language check',async({page},info)=>{
  await fake(page);
  await withLocalModel(page,info,offline,async()=>{
    const {open,start,lang,status,close,dialog}=controls(page);
    await page.evaluate(()=>voice.capability='pending');
    await open.click();
    await expect(status).toContainText('Проверяю');
    await expect(start).toBeDisabled();
    await page.evaluate(()=>voice.capability='downloadable');
    await lang.selectOption('en-US');
    await expect(status).toContainText('пакет');
    await page.evaluate(()=>voice.complete('available'));
    await expect(start).toBeDisabled();
    expect(await page.evaluate(()=>voice.installed)).toBeUndefined();
    await page.getByRole('button',{name:'Скачать языковой пакет'}).click();
    await expect(start).toBeEnabled();
    expect(await page.evaluate(()=>voice.installed)).toEqual({langs:['en-US'],processLocally:true});
    expect(await page.evaluate(()=>voice.started)).toEqual([]);
    await page.evaluate(()=>{voice.capability='available';voice.refuse=true});
    await lang.selectOption('ru-RU');
    await start.click();
    await expect(status).toContainText('не подтвердил');
    await close.click();
    await expect(dialog).toHaveCount(0);
    await page.evaluate(()=>delete window.SpeechRecognition);
    await open.click();
    await expect(status).toContainText('не подтвердил');
    await expect(start).toBeDisabled();
    await close.click();
    expect(await page.evaluate(()=>voice.started)).toEqual([]);
  });
});

test('denial, escape and hiding the page stop recognition and discard late results',async({page},info)=>{
  await fake(page);
  await withLocalModel(page,info,offline,async()=>{
    const {open,start,draft,dialog,preview,status,close}=controls(page);
    await open.click();
    await start.click();
    await page.evaluate(()=>voice.rec.onerror({error:'not-allowed'}));
    await expect(status).toContainText('запрещён');
    await start.click();
    await page.keyboard.press('Escape');
    await expect(dialog).toHaveCount(0);
    await page.evaluate(()=>voice.rec.result('old'));
    await open.click();
    await start.click();
    await page.evaluate(()=>{
      Object.defineProperty(document,'hidden',{value:true,configurable:true});
      document.dispatchEvent(new Event('visibilitychange'));
      delete document.hidden;
      voice.rec.result('late');
    });
    await expect(status).toContainText('прервана');
    await expect(preview).toHaveValue('');
    expect(await page.evaluate(()=>voice.aborted)).toBe(3);
    await close.click();
    await expect(draft).toHaveValue('');
  });
});

test('the installed browser checks local support without opening a microphone',async({page,browser},info)=>{
  // Playwright's reduced chrome-headless-shell crashes on the native available() call.
  test.skip(!/[/\\](chrome|msedge)(\.exe)?$/i.test(process.env.BFG_TEST_CHROMIUM||''),'Requires the full Chromium browser');
  await withLocalModel(page,info,offline,async()=>{
    const {open,start,status,close}=controls(page);
    const permission=async()=>page.evaluate(async()=>(await navigator.permissions.query({name:'microphone'})).state);
    const before=await permission();
    await open.click();
    await expect(status).not.toContainText('Проверяю');
    await expect(status).not.toHaveText('');
    const enabled=await start.isEnabled();
    const support=await page.evaluate(async()=>{
      const R=window.SpeechRecognition||window.webkitSpeechRecognition;
      if(!R?.available||!('processLocally' in new R()))return 'unsupported';
      try{return await R.available({langs:['ru-RU'],processLocally:true})}catch{return 'denied'}
    });
    console.log('On-device speech in Chromium',browser.version(),support);
    expect(enabled).toBe(support==='available');
    if(support==='downloadable'&&await page.evaluate(()=>typeof (window.SpeechRecognition||window.webkitSpeechRecognition).install==='function')){
      await expect(page.getByRole('button',{name:'Скачать языковой пакет'})).toBeVisible();
    }
    expect(await permission()).toBe(before);
    await close.click();
  });
});

test('native Russian dictation from a synthetic WAV stays in the unsent draft',async({playwright},info)=>{
  test.skip(!process.env.BFG_TEST_SPEECH_RU,'Opt in with a synthetic Russian PCM WAV and a full Chromium build');
  test.setTimeout(240_000);
  const {isAbsolute,join}=await import('node:path');
  const {statSync,rmSync,readFileSync,mkdtempSync}=await import('node:fs');
  const audio=process.env.BFG_TEST_SPEECH_RU;
  expect(isAbsolute(audio)&&statSync(audio).isFile()).toBe(true);
  expect(process.env.BFG_TEST_CHROMIUM).toMatch(/[/\\](chrome|msedge)(\.exe)?$/i);
  const profile=mkdtempSync(join(info.project.outputDir,'voice-'));
  let context;
  try{
    context=await playwright.chromium.launchPersistentContext(profile,{
      executablePath:process.env.BFG_TEST_CHROMIUM,locale:'ru-RU',headless:true,
      // Use Chrome's own speech defaults and sandbox. The language pack goes
      // into the test profile and is discarded when the browser closes.
      ignoreDefaultArgs:true,
      args:['--remote-debugging-pipe','--user-data-dir='+profile,'--headless=new','--no-default-browser-check',
        '--no-first-run','--disable-gpu','--use-fake-device-for-media-stream','--use-fake-ui-for-media-stream']
    });
    const page=context.pages()[0]||await context.newPage();
    let calls=0;
    await withLocalModel(page,info,(_,res)=>{calls++;res.end()},async()=>{
      const {open,start,preview,insert,draft,dialog,status,lang}=controls(page);
      await open.click();
      await expect(lang).toHaveValue('ru-RU');
      await expect(status).not.toContainText('Проверяю');
      console.log('Initial speech state',await status.innerText());
      const pack=page.getByRole('button',{name:'Скачать языковой пакет'});
      if(await pack.isVisible())await pack.click();
      await expect(status).not.toHaveText('Установка пакета…',{timeout:150_000});
      await expect(status).not.toContainText('Проверяю');
      console.log('Local pack',await status.innerText());
      await expect(start).toBeEnabled();
      // In headless Chrome the speech service bypasses Playwright's fake
      // microphone. Pass a real Web Audio track to the native recognizer.
      // Keep every result and error event from the browser intact.
      await page.evaluate(async data=>{
        const context=new AudioContext({sampleRate:16000});
        const source=context.createBufferSource();
        const bytes=Uint8Array.from(atob(data),c=>c.charCodeAt(0));
        source.buffer=await context.decodeAudioData(bytes.buffer);
        const sink=context.createMediaStreamDestination();
        source.connect(sink);
        const [track]=sink.stream.getAudioTracks();
        const proto=(window.SpeechRecognition||window.webkitSpeechRecognition).prototype;
        const native=proto.start;
        proto.start=function(){
          if(!this.processLocally||this.lang!=='ru-RU')throw new Error('Expected local Russian speech');
          this.addEventListener('end',()=>{track.stop();context.close()},{once:true});
          context.resume();
          this.addEventListener('audiostart',()=>source.start(),{once:true});
          return native.call(this,track);
        };
      },readFileSync(audio).toString('base64'));
      await start.click();
      await expect(start).toBeEnabled({timeout:25_000});
      console.log('Final state',await status.innerText());
      await expect(preview).toHaveValue(/проверка связи.*сегодня хорошая погода/i);
      await expect(insert).toBeEnabled();
      const phrase=await preview.inputValue();
      console.log('Recognized synthetic speech',phrase);
      await expect(draft).toHaveValue('');
      await insert.click();
      await expect(dialog).toHaveCount(0);
      await expect(draft).toHaveValue(phrase);
      expect(calls).toBe(0);
    });
  }finally{
    try{await context?.close()}
    finally{rmSync(profile,{recursive:true,force:true,maxRetries:4})}
  }
});
