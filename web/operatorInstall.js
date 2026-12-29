// Deliberately separate from chat, drafts, telemetry and settings persistence.
window.operatorInstall=(parent,id,request,el,active,alias,refresh,bind,relays=[])=>{
  const listen=active||bind||'0.0.0.0:7744';
  if(document.querySelector('.ssh-install'))return;
  const d=el(document.body,'dialog','','palette prefs ssh-install');
  d.onkeydown=e=>e.stopPropagation();
  d.style.overflowWrap='anywhere';
  d.setAttribute('aria-label','Установка по SSH');
  const top=el(d,'header');
  el(top,'h2','Установка по SSH');
  function button(target,label,onClick,primary=false){
    const b=el(target,'button',label,primary?'primary':'');
    b.onclick=onClick;return b;
  }
  button(top,'×',()=>d.close()).setAttribute('aria-label','Закрыть установку');
  const note=el(d,'p','Сначала проверим ключ узла. Данные входа будут отправлены только после подтверждения.');
  const box=el(d,'article','','prefs-list');
  function field(title,value='',type='text'){
    const label=el(box,'label',title);
    const input=el(label,'input');
    input.type=type;
    input.autocomplete=type==='password'?'new-password':'off';
    input.spellcheck=false;input.value=value;
    input.style.cssText='display:block;width:100%;max-width:100%;margin:4px 0 12px;box-sizing:border-box';
    return input;
  }
  const getRoute=window.operatorRoute.pick(box,el,relays,field);
  const address=field('IP узла или IP:порт');
  address.placeholder='192.0.2.1';
  const user=field('Логин');
  const methods=el(box,'div','','prefs-actions');
  const password=field('Пароль','','password');
  const key=field('Файл закрытого ключа Ed25519','','file');
  const pass=field('Пароль к ключу, если есть','','password');
  const suggested='node-'+crypto.randomUUID().slice(0,8);
  const name=field('Имя узла',alias||suggested);
  name.maxLength=48;
  const clear=()=>{password.value=pass.value=key.value=''};
  const byPassword=button(methods,'Пароль',()=>select(false));
  const byKey=button(methods,'Ключ',()=>select(true));
  let byFile=false,busy=false,submitted=false;
  function select(v){
    clear();byFile=v;
    byPassword.setAttribute('aria-pressed',String(!v));
    byKey.setAttribute('aria-pressed',String(v));
    byPassword.className=v?'':'primary';byKey.className=v?'primary':'';
    password.parentElement.hidden=v;
    key.parentElement.hidden=pass.parentElement.hidden=!v;
  }
  select(false);
  const info=el(d,'p');
  info.style.whiteSpace='pre-line';
  info.setAttribute('role','alert');info.tabIndex=-1;
  const actions=el(d,'div','','prefs-actions');
  function error(text){
    info.textContent=text;info.focus();
  }
  function edit(){
    actions.replaceChildren();
    info.textContent='';box.hidden=false;
    button(actions,'Отмена',()=>d.close());
    button(actions,'Проверить параметры',confirm,true);
  }
  async function confirm(){
    if(busy)return;
    address.value=address.value.trim();user.value=user.value.trim();
    const relay=getRoute(error);
    if(relay===null)return;
    const ip=address.value;
    const remote=ip.includes(':')&&!ip.endsWith(']')?ip:ip+':22';
    const node=name.value.trim()||suggested;
    if(!/^[a-zA-Z0-9_-]{1,48}$/.test(node))return error('Имя узла может содержать латинские буквы, цифры, дефис и подчёркивание.');
    if(!ip||!user.value)return error('Укажите IP узла и логин.');
    const file=key.files[0];
    if(byFile?(!file||file.size>16384):!password.value)
      return error('Укажите пароль или файл ключа до 16 КиБ.');
    busy=true;box.hidden=true;actions.replaceChildren();info.textContent='Получаю ключ SSH…';
    try{
      const data=await request({id,...(relay?{relay}:{}),address:remote,listen,start:!active},undefined,'operator-preview');
      if(!d.open)return;
      if(data.error){edit();error(data.error);return}
      const {fingerprint,agent,known,proof}=data;
      if(!/^SHA256:[a-zA-Z0-9+/]{43}$/.test(fingerprint)||!agent||!proof)throw Error();
      info.textContent=node+' · '+user.value+'@'+remote+'\n'+
        (known?'Ключ SSH уже проверен.':'Сверьте ключ Ed25519 с консолью узла.')+'\n'+fingerprint+'\n\n'+
        (active?'':'Включить приём на '+listen+'\n')+(relay?'Relay · '+relay.origin:'Адрес для связи с агентом · '+agent)+'\n'+
        'Проверенная предыдущая установка на этом узле будет заменена. Активные задания прерываться не будут.'+'\n'+
        'Агент создаст папку ZeroAgent-Operator и запустит Оператор под учётной записью SSH сейчас и при загрузке узла. В Linux для root создаётся системная служба с правами root, для остальных пользователей включается linger. В Windows добавляется задание. Оператор будет получать подписанные обновления в простое. По умолчанию изменения требуют подтверждения.';
      const back=button(actions,'Назад',edit);
      button(actions,known?'Установить':'Доверять и установить',()=>submit(node,remote,agent,fingerprint,proof,relay),true);
      back.focus();
    }catch{if(d.open){edit();error('Проверьте IP, порт и состояние приёма.')}}
    finally{busy=false;if(submitted&&!d.open&&parent.open)refresh()}
  }
  async function submit(node,remote,agent,fingerprint,proof,relay){
    if(busy)return;
    busy=true;actions.replaceChildren();info.textContent='Устанавливаю Оператор и жду ответа после запуска… Окно можно закрыть.';
    info.focus();
    let credentials;
    try{
      credentials={address:remote,login:user.value,fingerprint};
      if(byFile){
        credentials.key=await key.files[0].text();
        if(pass.value)credentials.passphrase=pass.value;
      }else credentials.password=password.value;
      clear();
      if(!d.open)return;
      submitted=true;
      const response=request({id,...(relay?{relay}:{}),listen,start:!active,agent,name:node,credentials,proof,autostart:true},undefined,'operator-install');
      credentials=null;
      const result=await response;
      if(!d.open)return;
      if(result.error){edit();error(result.error);return}
      if(result.running&&result.autostart){
        note.textContent=node+' · '+'Оператор запущен, узел на связи.';
        info.textContent='Автозапуск при загрузке включён. В чате укажите имя или уникальную метку узла. Для групп нужен доступ проекта.';
      }else{
        note.textContent=result.autostart?'Автозапуск включён, но узел не ответил. Проверьте службу на узле.':'Узел зарегистрирован. Автозапуск не подтверждён. Проверьте на узле';
        info.textContent=result.linux?'~/ZeroAgent-Operator/bfg operator autostart status':'.\\ZeroAgent-Operator\\bfg.exe operator autostart status';
      }
      button(actions,'Готово',()=>d.close(),true).focus();
    }catch{
      if(d.open){edit();error('Проверьте параметры, сеанс и состояние узла перед повтором.')}
    }finally{
      credentials=null;clear();busy=false;
      if(!d.open&&parent.open)refresh();
    }
  }
  d.onclose=()=>{clear();d.remove();if(submitted&&parent.open)refresh()};
  edit();d.showModal();address.focus();
};
