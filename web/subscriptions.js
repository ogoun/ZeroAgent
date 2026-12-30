import {el} from './viewMode.js';

const errors={
  proxy:'Введите HTTP-прокси в формате http://host:port или http://user:password@host:port.',
  env:'В ~/.codex/.env нужен HTTPS_PROXY с адресом HTTP-прокси. В NO_PROXY допустимы только локальные адреса. Можно выбрать другой способ подключения.',
  auth:'Сеанс отклонён. Войдите в ChatGPT заново.',
  catalog:'Не удалось получить модели. Проверьте подключение и прокси, затем повторите.',
  connect:'Не удалось запустить посредник. Проверьте вход и наличие zam proxy serve.',
  empty:'Модель недоступна. Обновите список и проверьте подписку.',
  login:'Вход не завершён. Проверьте браузер на компьютере с bfg и настройки прокси.',
  storage:'Не удалось прочитать или сохранить профиль bfg.',
  alias:'Введите короткое имя латиницей. Допустимы цифры, точка, дефис и подчёркивание.',
  exists:'Это имя уже занято. Выберите другое.',
  stale:'Состояние изменилось. Откройте выбор модели заново.'
};

window.subscriptions=(d,id,request,send,act,loadModule,data)=>{
  if(!d.open)return;
  const buttons=el(d,'nav','','prefs-actions');
  d.querySelector('header').after(buttons);
  if(!document.documentElement.dataset.relay){
    const add=el(buttons,'button','Подключить подписку ChatGPT','primary');
    add.onclick=()=>{add.disabled=true;setup(d,id,request,act)};
  }
  if(act&&!data.general){
    const connect=el(buttons,'button','Подключить llama.cpp');
    connect.onclick=async()=>{
      connect.disabled=true;
      try{
        const open=await loadModule('settings');
        if(!d.open)return;
        await open(id,request,send,act,loadModule,true,()=>d.open);
        d.close();
      }catch{el(d,'p','Не удалось открыть настройки. Закройте окно и повторите.');connect.disabled=false}
    };
  }
};
async function setup(d,id,request,act){
  const controller=new AbortController();
  d.addEventListener('close',()=>controller.abort(),{once:true});
  const box=el(d,'section','','prefs-list');
  d.querySelector('header').after(box);
  const title=el(box,'h3','Подписка ChatGPT');
  const message=el(box,'p');
  message.setAttribute('role','status');
  const fields=el(box,'section');
  const post=async(action,values={})=>{
    const data=await request({id,action,...values},controller.signal,'subscriptions');
    if(data.error)throw data.error;
    return data;
  };
  async function run(work,note='Проверяем…'){
    if(fields.inert)return;
    fields.inert=true;
    message.textContent=note;
    try{await work()}
    catch(e){message.textContent=errors[e]||errors.stale;message.scrollIntoView({block:'nearest'})}
    finally{fields.inert=false}
  }
  function show(state,saved=false){
    fields.replaceChildren();
    message.textContent=saved?'Настройки сети сохранены.':state.signed?'Вход в ChatGPT выполнен.':'Для bfg нужен отдельный вход через Codex. Браузер откроется на этом компьютере.';
    el(fields,'p','Одна учётная запись и настройки сети для всех подключений ChatGPT в этом профиле bfg.');
    const route=el(el(fields,'label','Прокси для ChatGPT'),'select');
    for(const [key,name] of [['codex','Как в Codex (~/.codex/.env)'],['custom','Указать HTTP-прокси'],['direct','Без внешнего прокси']])el(route,'option',name).value=key;
    route.value=state.route;
    const label=el(fields,'label','Адрес HTTP-прокси');
    const url=el(label,'input');
    url.type='password';url.autocomplete='off';url.maxLength=2048;
    url.placeholder=state.route==='custom'?'Сохранён. Введите новый для замены.':'http://user:password@host:port';
    const nav=el(fields,'nav','','prefs-actions');
    const save=el(nav,'button','Сохранить прокси');
    const actions=el(fields,'section');
    const choices=el(fields,'section');
    function update(){
      label.hidden=route.value!=='custom';
      if(label.hidden)url.value='';
      save.disabled=route.value===state.route&&!url.value;
      actions.hidden=choices.hidden=!save.disabled;
    }
    route.onchange=url.oninput=update;
    update();
    save.onclick=()=>run(async()=>{
      const next=await post('save',{route:route.value,proxy:url.value,revision:state.revision});
      url.value='';
      show(next,true);
    });
    if(!state.ready)el(actions,'p',errors.env);
    if(!state.codex||!state.zam)el(actions,'p','Установите и добавьте в PATH, затем перезапустите bfg — '+[!state.codex&&'codex',!state.zam&&'zam'].filter(Boolean).join(', '));
    if(!state.codex||!state.zam){
      if(!state.codex){
        el(actions,'p','Установите Node.js с npm, затем в терминале выполните');
        el(actions,'pre','npm install -g @openai/codex');
      }
      if(!state.zam){
        el(actions,'p','В ZeroAIMemory откройте «Подключение агента» и скопируйте команду установки zam для компьютера с bfg.');
        el(actions,'pre',state.platform==='windows'?'Get-Command zam':'command -v zam');
      }
      el(actions,'button','Проверить снова').onclick=()=>run(async()=>show(await post('status')));
    }
    if(!state.ready||!state.codex||!state.zam)return;
    const row=el(actions,'nav','','prefs-actions');
    const login=el(row,'button',state.signed?'Войти заново':'Войти в ChatGPT',state.signed?'':'primary');
    login.onclick=()=>run(async()=>{
      show(await post('login'));
      await catalog();
    },'Завершите вход в браузере на этом компьютере. Ожидание до 10 минут.');
    if(state.signed)el(row,'button','Загрузить модели','primary').onclick=()=>run(catalog);
  }
  async function catalog(){
    message.textContent='Загружаем модели подписки…';
    const data=await post('catalog');
    message.textContent='Вход в ChatGPT выполнен.';
    const choices=fields.lastElementChild;
    choices.replaceChildren();
    const model=el(el(choices,'label','Модель подписки'),'select');
    for(const slug of data.models)el(model,'option',slug).value=slug;
    const alias=el(el(choices,'label','Имя подключения'),'input');
    alias.maxLength=64;
    model.onchange=()=>{alias.value=model.value};
    model.onchange();
    const add=el(el(choices,'nav','','prefs-actions'),'button','Добавить и выбрать','primary');
    add.onclick=()=>run(async()=>{
      const result=await post('add',{model:model.value,alias:alias.value.trim()});
      await act(id,'reply','/model '+result.id);
      d.close();
    });
    model.scrollIntoView({block:'nearest'});
  }
  title.scrollIntoView({block:'nearest'});
  await run(async()=>show(await post('status')));
};
