import ruDraft from '../crates/za-agent/src/transfer.ru.txt?raw';
import enDraft from '../crates/za-agent/src/transfer.en.txt?raw';

// The server assignment stays read-only. Only a fixed task for bfg's native
// tools can be placed in the composer. It never contains a URL, token or server text.
window.projectMemory=async(id,request,{session,field,feed,navigate},act,load)=>{
  // The new ready event can arrive before the save request closes the previous dialog.
  const previous=document.querySelector('dialog.zam[open]');
  if(session.picker&&previous)
    await new Promise(resolve=>previous.addEventListener('close',resolve,{once:true}));
  if(document.querySelector('dialog[open]'))return;
  const cause=session.picker;
  session.picker='';
  const get=action=>request({id,action},undefined,'memory');
  const state=await get('project');
  if(document.querySelector('dialog[open]')||act&&!field?.isConnected)return;
  for(const name of ['memory','projectMemory'])if(!document.getElementById(name+'-style')){
    const css=document.createElement('link');
    css.id=name+'-style';css.rel='stylesheet';css.href='./'+name+'.css';document.head.append(css);
  }
  function el(root,tag,text='',cls=''){
    const n=document.createElement(tag);n.textContent=text;n.className=cls;root.append(n);return n;
  }
  const box=el(document.body,'dialog','','palette zam project-memory');
  box.onclose=()=>box.remove();
  const head=el(box,'header');
  const title=el(head,'h2',session.entry);
  box.setAttribute('aria-label',session.entry);
  const close=el(head,'button','×');
  close.setAttribute('aria-label','Закрыть настройки');
  close.onclick=()=>box.close();
  el(box,'p',session.project);
  const server=state.configured&&state.enabled;
  const tag={off:'Выключена',read:'Только чтение',full:'Полный доступ',hints:'Подсказки'};
  const status=el(box,'output',tag[state.mode]+(state.binding?' · '+state.binding[1]:''),state.mode==='off'?'':'ok');
  status.setAttribute('role','status');
  const err=el(box,'p','','warn');
  err.setAttribute('role','alert');
  const area=el(box,'section');
  const footer=el(box,'footer');
  if(!act){
    el(area,'p',state.url||'');
    if(state.binding)el(area,'p',state.binding[0]);
    el(area,'p','Во время задачи настройки доступны для просмотра.');
    for(const [text,cmd] of [['История памяти','activity'],['Очередь памяти','queue'],['Сеанс в ZeroAIMemory','session']])
      el(footer,'button',text).onclick=()=>{box.close();navigate('/memory '+cmd)};
    box.showModal();return;
  }
  const activity={busy:false};
  async function send(command){
    if(activity.busy)return;
    activity.busy=true;
    try{await act(id,'reply',command);box.close()}
    catch{err.textContent='Откройте настройки заново.';activity.busy=false}
  }
  function button(root,label,click,cls=''){
    const b=el(root,'button',label,cls);
    b.onclick=click;return b;
  }
  function option(select,key,label){el(select,'option',label).value=key}
  function serverSetup(){
    box.close();
    load('memory').then(open=>open(id,request,'project',act,load));
  }
  const assignment=(import.meta.env.MODE==='ru'?ruDraft:enDraft).trim();
  function preview(){
    const details=el(area,'details');
    el(details,'summary','Задание для bfg');
    el(details,'p',assignment);
    return details;
  }
  if(['transfer','transfer-synced','transfer-failed'].includes(cause) && state.binding && state.mode==='full'){
    title.textContent='Задание агенту на перенос';
    box.setAttribute('aria-label',title.textContent);
    el(area,'p','Перенос может занять много времени и токенов. Проверьте задание перед отправкой.');
    if(cause==='transfer-synced'){
      el(area,'p','Карта кода обновлена. Сводка в диалоге.','ok').setAttribute('role','status');
    }else{
      if(cause==='transfer-failed')
        err.textContent='Не удалось подтвердить обновление карты. Подробности в диалоге. Можно продолжить перенос без карты.';
      if(state.mapEligible)
        button(area,'Обновить карту кода перед переносом',()=>send('/memory sync transfer'));
    }
    const ref=el(area,'div');
    preview();
    const insert=button(footer,'В черновик bfg',()=>{
      if(field.value.trim()||field.disabled||!field.isConnected)return;
      field.value=assignment;
      field.dispatchEvent(new Event('input',{bubbles:true}));
      box.close();field.focus();
    },'primary');
    if(field.value.trim()||document.querySelector('.composer .attachment')){
      insert.disabled=true;
      el(area,'p','Сохраните черновик и уберите вложение перед вставкой задания.','warn');
    }
    const note=el(ref,'p','Загружаем задание ZeroAIMemory…');
    box.showModal();
    const response=await get('migration').catch(()=>({}));
    if(!box.open)return;
    if(response.prompt){
      note.textContent='Исходное задание ZeroAIMemory для внешних агентов';
      const text=el(ref,'textarea');
      text.readOnly=true;text.spellcheck=false;text.rows=7;text.value=response.prompt;
      text.setAttribute('aria-label','Текст задания на перенос');
      button(ref,'Копировать',async e=>{
        const target=e.currentTarget;
        try{await navigator.clipboard.writeText(text.value);target.textContent='Скопировано'}
        catch{text.focus();text.select()}
      });
    }else note.textContent='Сервер не вернул исходное задание. Доступен вариант для bfg.';
    return;
  }
  const disconnect=()=>send('/memory project disconnect');
  if(session.linked||session.bind||state.mode!=='off')
    button(footer,session.linked?'Отключить для проекта':'Работать без памяти',disconnect,'forget');
  if(!server){
    el(area,'p','Укажите адрес и токен сервера. Они не попадут в диалог.');
    button(footer,'Подключить сервер',serverSetup,'primary');
    box.showModal();return;
  }
  if(state.file&&!state.binding){
    el(area,'p',state.trusted?'Проверьте файл .zeroaimemory/solution.toml. Он не будет заменён.':'Для проверки привязки подтвердите доверие к этой папке.');
    if(!state.trusted)button(footer,'Проверить доверие',()=>send('/memory project trust'),'primary');
    box.showModal();return;
  }
  let pick;
  if(!state.file){
    pick=el(el(area,'label','Решение проекта'),'select');
    option(pick,'new','Создать здесь по имени папки');
    el(area,'p','В текущей папке появится .zeroaimemory/solution.toml. Файлы проекта останутся на месте.');
  }else el(area,'p',state.binding[0]);
  const access=el(el(area,'label','Доступ к памяти проекта'),'select');
  for(const key of ['read','hints','full'])option(access,key,tag[key]);
  access.value=['read','hints','full'].includes(cause)?cause:(state.mode==='off'?'read':state.mode);
  let prior=access.value;
  const help=el(area,'p');
  const toggle=el(area,'label','','remember');
  const transfer=el(toggle,'input');
  transfer.type='checkbox';
  toggle.append('Подключить с переносом данных');
  const note=el(area,'p','Подготовить задание агенту для переноса истории и знаний проекта. Потребуется полный доступ.');
  const sample=preview();
  const save=button(footer,session.linked?'Применить':'Подключить',()=>{
    const target=pick?pick.value:'current';
    send('/memory project '+access.value+' '+target+(transfer.checked?' transfer':' keep'));
  },'primary');
  function update(){
    help.textContent={full:'Подсказки, поиск, чтение и запись. Подтвердите доступ до начала работы.',read:'Подсказки, поиск и чтение. Запись отключена.',hints:'Только автоматические подсказки к задачам.'}[access.value];
    sample.hidden=!transfer.checked;
    note.hidden=transfer.checked;
    save.textContent=transfer.checked?'Подготовить перенос':session.linked?'Применить':'Подключить';
  }
  access.onchange=()=>{if(access.value!=='full')transfer.checked=false;update()};
  transfer.onchange=()=>{
    if(transfer.checked){prior=access.value;access.value='full'}
    else access.value=prior;
    update();
  };
  update();
  el(area,'p','Доступ сохранится для этой папки. При смене доверия, решения, сервера или токена потребуется новое подтверждение.');
  const answer=feed?.findLast(row=>row.kind==='delta'&&row.origin===session.project&&row.run);
  if(state.mode==='full'&&state.binding&&!session.general){
    function panel(name,label){
      const root=el(area,'details');
      el(root,'summary',label);
      root.ontoggle=async()=>{
        if(!root.open)return;
        root.ontoggle=null;
        try{
          const open=await load(name);
          if(box.open)open({id,request,state,root,el,button,answer,activity});
        }catch{err.textContent='Откройте настройки заново.'}
      };
    }
    if(answer)panel('reportReview','Сохранить последний ответ как отчёт');
    panel('agentImport','Импорт из другого агента');
  }
  const advanced=el(area,'details');
  el(advanced,'summary','Сервер и карта кода');
  el(advanced,'p',state.url||'');
  button(advanced,'Настройки сервера',serverSetup);
  if(state.mode==='full'){
    for(const [label,cmd] of [['Обновить карту',''],['Автообновление карты',' auto'],['Отключить автообновление',' off']])
      button(advanced,label,()=>send('/memory sync'+cmd));
  }
  box.showModal();
  if(pick){
    save.disabled=true;
    const data=await get('solutions').catch(()=>({}));
    if(!box.open)return;
    if(data.error||!data.solutions){
      err.textContent=data.error||'Откройте настройки заново.';
      return;
    }
    for(const [key,name] of data.solutions)option(pick,key,name+' · '+key.slice(0,8));
    save.disabled=false;
  }
};
