window.relaySetup=({parent,s,add,btn,row,request,done})=>{
  const d=add(parent,'dialog');
  d.className='palette relay';
  const heading=s?"Удалить службу Relay":"Добавить Relay";
  d.setAttribute('aria-label',heading);
  const title=row(d);
  add(title,'h2',heading);
  btn(title,'×',()=>d.close()).setAttribute('aria-label',"Закрыть");
  const form=add(d,'form');
  function field(text,name,type='text',value=''){
    const label=add(form,'label',text);
    const el=add(label,type==='textarea'?'textarea':Array.isArray(type)?'select':'input');
    el.name=name;el.autocomplete='off';
    if(Array.isArray(type))for(const [v,t] of type)el.add(new Option(t,v));
    else if(type!=='textarea')el.type=type;
    el.value=value;
    return el;
  }
  const action=field("Способ подключения",'action',[
    ['install',"Установить по SSH"],['add',"Подключить существующий Relay"]],'install');
  const url=field("Внешний адрес Relay",'url','url');
  url.placeholder='https://relay.example.org';
  const alias=field("Имя агента на странице входа",'alias');
  alias.placeholder='office-pc';alias.pattern='[a-zA-Z0-9_\\-]{1,48}';
  const key=field("Ключ Relay",'key','password');
  const mode=field("Публикация",'mode',[['proxy','Traefik · HTTPS'],['tls',"Проброс порта · TLS"]],'proxy');
  const listen=field("Адрес и порт службы",'listen','text','127.0.0.1:8787');
  const cert=field("Путь к цепочке сертификатов на сервере",'cert');
  const priv=field("Путь к закрытому ключу TLS на сервере",'priv');
  const address=field("Адрес SSH с портом",'address','text',s?.ssh||'');
  address.placeholder='192.0.2.5:22';
  if(s)address.readOnly=true;
  const login=field("Пользователь SSH",'login');
  const auth=field("Вход по SSH",'auth',[['pass',"Пароль"],['key',"Ключ Ed25519"]],'pass');
  const pass=field("Пароль SSH",'pass','password');
  const pem=field("Закрытый ключ Ed25519",'pem','textarea');
  const phrase=field("Пароль ключа (необязательно)",'phrase','password');
  const note=add(form,'p');
  if(!s)add(form,'p',"Используйте доверенный сервер. Relay видит трафик сеанса. Имя агента видно до входа. Для имени подходят латиница, цифры, дефис и подчёркивание.");
  const status=add(form,'p');status.setAttribute('role','status');
  const bar=row(form);
  btn(bar,"Отмена",()=>d.close());
  const go=add(bar,'button');go.className='primary';
  const update=()=>{
    const install=!s&&action.value==='install', ssh=install||!!s, proxy=mode.value==='proxy';
    const show=(el,yes)=>{el.parentElement.hidden=!yes;el.required=yes&&el!==phrase;el.disabled=!yes};
    for(const el of [action,url,alias])show(el,!s);
    show(key,!ssh);
    for(const el of [mode,listen])show(el,install);
    for(const el of [cert,priv])show(el,install&&!proxy);
    for(const el of [address,login,auth])show(el,ssh);
    show(pass,ssh&&auth.value==='pass');
    for(const el of [pem,phrase])show(el,ssh&&auth.value==='key');
    go.textContent=s?"Удалить службу":install?"Установить":"Подключить";
    note.textContent=s?"Служба остановится для всех агентов. Данные и задачи агентов останутся на их компьютерах.":install&&proxy?"Направьте HTTPS и WebSocket из Traefik на этот HTTP-порт. Закройте прямой доступ к порту извне.":'';
  };
  mode.onchange=()=>{listen.value=mode.value==='proxy'?'127.0.0.1:8787':'0.0.0.0:8443';update()};
  action.onchange=auth.onchange=update;
  const errors={
    boot:"Проверьте автозапуск, права на службу, порт и файлы TLS. Запись Relay сохранена.",
    auth:"Проверьте пользователя, пароль или ключ SSH.",
    ssh:"Проверьте адрес SSH и ключ хоста Ed25519.",
    timeout:"Истекло время ожидания. Проверьте службу перед повтором.",
    platform:"Для этой системы нет подходящей сборки bfg.",
    transfer:"Не удалось проверить файлы по SFTP.",
    directory:"Проверьте каталог ZeroAgent-Relay и права доступа."
  };
  const submit=async body=>{
    const v=await request(body,null,'relay');
    if(v.error)throw v.error;
    return v;
  };
  form.onsubmit=async e=>{
    e.preventDefault();go.disabled=true;
    status.textContent="Проверка…";
    try{
      const data={url:url.value.trim().replace(/\/$/,''),alias:alias.value.trim()};
      if(!s&&action.value==='add')await submit({op:'add',...data,key:key.value.trim()});
      else{
        const {fingerprint}=await submit({op:'preview',address:address.value});
        if(!d.open)return;
        if(!confirm(go.textContent+' · '+address.value+'\nEd25519 · '+fingerprint+'\n'+"Сверьте отпечаток ключа хоста перед подключением.")){
          status.textContent='';return;
        }
        const credentials={address:address.value,fingerprint,login:login.value,...(auth.value==='pass'?{password:pass.value}:{key:pem.value,passphrase:phrase.value||null})};
        const proxy=mode.value==='proxy';
        status.textContent="Выполняется…";
        await submit(s?{op:'uninstall',id:s.id,credentials}:{op:'install',credentials,config:{...data,listen:listen.value,behind_proxy:proxy,cert:proxy?null:cert.value,private_key:proxy?null:priv.value}});
      }
      d.close();
    }catch(error){status.textContent=errors[error]||"Проверьте адрес, имя, ключ и существующие подключения."}
    finally{go.disabled=false}
  };
  d.onclose=()=>{form.reset();d.remove();done()};
  update();d.showModal();
};
