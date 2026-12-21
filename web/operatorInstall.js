// Deliberately separate from chat, drafts, telemetry and settings persistence.
window.operatorInstall=(parent,id,request,el,listen,alias,refresh)=>{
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
  const note=el(d,'p','Одна машина с такой же ОС и архитектурой. Нужны SSH и SFTP с общей домашней папкой. Агент должен быть доступен узлу по адресу '+listen+'.');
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
  const name=field('Имя узла',alias);
  name.maxLength=48;
  const address=field('Адрес SSH с портом');
  address.placeholder='192.0.2.1:22';
  const user=field('Логин');
  const fingerprint=field('Отпечаток ключа хоста Ed25519');
  fingerprint.placeholder='SHA256:…';
  el(box,'small','Сверьте отпечаток на самом узле или получите у его администратора. Пароль и ключ используются только для этой установки.');
  const methods=el(box,'nav','','prefs-actions');
  const password=field('Пароль','','password');
  const key=field('Файл закрытого ключа Ed25519','','file');
  const pass=field('Пароль к ключу, если есть','','password');
  const clear=()=>{password.value=pass.value=key.value=''};
  const byPassword=button(methods,'Пароль',()=>select(false));
  const byKey=button(methods,'Ключ',()=>select(true));
  let byFile=false,busy=false;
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
  function confirm(){
    const file=key.files[0];
    name.value=name.value.trim();user.value=user.value.trim();
    fingerprint.value=fingerprint.value.trim();address.value=address.value.trim();
    if(!/^[a-zA-Z0-9_-]{1,48}$/.test(name.value))return error('Имя узла может содержать латинские буквы, цифры, дефис и подчёркивание.');
    if(!address.value||!user.value||!/^SHA256:[a-zA-Z0-9+/]{43}$/.test(fingerprint.value))
      return error('Укажите адрес с портом, логин и отпечаток SHA256.');
    if(byFile?(!file||file.size>16384):!password.value)
      return error('Укажите пароль или файл ключа до 16 КиБ.');
    if(!address.value.startsWith('127.')&&!address.value.startsWith('[::1]')&&listen.startsWith('127.'))
      return error('Для удалённого узла включите приём на доступном ему сетевом адресе агента.');
    box.hidden=true;
    info.textContent='Установить Оператор «'+name.value+'» на '+user.value+'@'+address.value+'? Создастся папка ZeroAgent-Operator и выполнится регистрация на '+listen+'. Автозапуск и права на задания останутся выключены.';
    actions.replaceChildren();
    const back=button(actions,'Назад',edit);
    button(actions,'Установить',submit,true);
    back.focus();
  }
  async function submit(){
    if(busy)return;
    busy=true;actions.replaceChildren();info.textContent='Проверяю узел и устанавливаю Оператор… Можно закрыть окно. Установка продолжится.';
    info.focus();
    let credentials;
    try{
      credentials={address:address.value,login:user.value,fingerprint:fingerprint.value};
      if(byFile){
        credentials.key=await key.files[0].text();
        if(pass.value)credentials.passphrase=pass.value;
      }else credentials.password=password.value;
      clear();
      if(!d.open)return;
      const response=request({id,listen,name:name.value,credentials},undefined,'operator-install');
      credentials=null;
      const result=await response;
      if(!d.open)return;
      if(result.error){edit();error(result.error);return}
      note.textContent='Узел зарегистрирован. В папке ZeroAgent-Operator на узле запустите Оператор с нужными разрешениями.';
      info.textContent='Для проверки связи выполните в PowerShell .\\bfg.exe operator run или в Linux ./bfg operator run.';
      button(actions,'Готово',()=>d.close(),true).focus();
    }catch{
      if(d.open){edit();error('Проверьте параметры, сеанс и состояние узла перед повтором.')}
    }finally{
      credentials=null;clear();busy=false;
      if(!d.open&&parent.open)refresh();
    }
  }
  d.onclose=()=>{clear();d.remove();if(!busy&&parent.open)refresh()};
  edit();d.showModal();(alias?address:name).focus();
};
