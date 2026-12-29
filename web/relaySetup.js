window.relaySetup=({parent,s,add,btn,row,request,done})=>{
  const d=add(parent,'dialog');
  d.className='palette relay';
  const heading=s?.upgrade?"Обновить службу Relay":s?"Удалить службу Relay":"Добавить Relay";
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
  const alias=field("Имя агента на странице входа",'alias');
  alias.placeholder='office-pc';alias.pattern='[a-zA-Z0-9_\\-]{1,48}';
  const key=field("Ключ Relay",'key','password');
  const mode=field("Публикация",'mode',[['proxy',"Через Traefik · HTTP внутри сети"],['tls',"Напрямую через роутер · автоматический HTTPS"]],'proxy');
  const url=field("Домен или публичный IP Relay",'url');
  url.placeholder='relay.example.org';
  const binds={proxy:'0.0.0.0:8787',tls:'0.0.0.0:8443'};
  const listen=field("Адрес и порт службы",'listen','text',binds.proxy);
  const note=add(form,'p');
  note.setAttribute('aria-live','polite');
  const terms=add(form,'p');
  const link=add(terms,'a',"Условия подписчика Let’s Encrypt");
  link.href='https://letsencrypt.org/repository/';
  link.target='_blank';link.rel='noopener noreferrer';
  const address=field("Адрес SSH с портом",'address','text',s?.ssh||'');
  address.placeholder='192.0.2.5:22';
  if(s)address.readOnly=true;
  const login=field("Пользователь SSH",'login');
  const auth=field("Вход по SSH",'auth',[['pass',"Пароль"],['key',"Ключ Ed25519"]],'pass');
  const pass=field("Пароль SSH",'pass','password');
  const pem=field("Закрытый ключ Ed25519",'pem','textarea');
  const phrase=field("Пароль ключа (необязательно)",'phrase','password');
  if(!s)add(form,'p',"Используйте доверенный сервер. Relay видит трафик сеанса. Имя агента видно до входа. Для имени подходят латиница, цифры, дефис и подчёркивание.");
  const status=add(form,'p');status.setAttribute('role','status');
  const bar=row(form);
  btn(bar,"Отмена",()=>d.close());
  const go=add(bar,'button');go.className='primary';
  const update=()=>{
    const install=!s&&action.value==='install', ssh=install||!!s, proxy=mode.value==='proxy';
    const show=(el,yes)=>{el.parentElement.hidden=!yes;el.required=yes&&el!==phrase;el.disabled=!yes};
    for(const el of [action,alias])show(el,!s);
    show(key,!ssh);
    for(const el of [mode,listen])show(el,install);
    const legacy=!ssh && /^[a-f0-9]{64}$/i.test(key.value.trim());
    show(url,(install&&!proxy)||legacy);
    terms.hidden=!install||proxy;
    for(const el of [address,login,auth])show(el,ssh);
    show(pass,ssh&&auth.value==='pass');
    for(const el of [pem,phrase])show(el,ssh&&auth.value==='key');
    go.textContent=s?.upgrade?"Обновить службу":s?"Удалить службу":install?"Установить":"Подключить";
    note.textContent=s?.upgrade?"Relay перезапустится. Подключения всех агентов ненадолго прервутся. Настройки и зарегистрированные устройства сохранятся.":s?"Служба остановится для всех агентов. Данные и задачи агентов останутся на их компьютерах.":
      !install?(legacy?"Для ключа старой версии нужен адрес Relay.":"Ключ новой версии уже содержит адрес подключения."):
      proxy?"Домен и HTTPS настройте только в Traefik. Направьте трафик на внутренний IP сервера и этот порт по HTTP. Разрешите доступ к порту только Traefik и агентам.":
      "Пробросьте внешний TCP-порт 443 на этот порт Relay. Relay сам получит и продлит сертификат. Установка означает согласие с условиями Let’s Encrypt.";
  };
  listen.oninput=()=>{binds[mode.value]=listen.value};
  mode.onchange=()=>{listen.value=binds[mode.value];update()};
  key.oninput=update;
  action.onchange=auth.onchange=update;
  const errors={
    public:"Укажите домен или публичный IP без пути и нестандартного порта. Проверьте адрес службы.",
    listen:"Проверьте адрес и порт службы.",
    boot:"Проверьте автозапуск, права на службу и доступность порта. Запись Relay сохранена.",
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
      const data={alias:alias.value.trim()};
      if(!url.disabled){
        const raw=url.value.trim();
        let u;
        try{u=new URL(raw.includes('://')?raw:'https://'+raw)}catch{throw 'public'}
        if(u.username||u.password||u.search||u.hash||u.pathname!=='/'||
          (action.value==='install'&&(u.protocol!=='https:'||u.port)))throw 'public';
        data.url=u.origin;
      }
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
        await submit(s?{op:s.upgrade?'upgrade':'uninstall',id:s.id,credentials}:{op:'install',credentials,config:{...data,listen:listen.value.trim(),behind_proxy:proxy}});
      }
      d.close();
    }catch(error){status.textContent=errors[error]||"Проверьте адрес, имя, ключ и существующие подключения."}
    finally{go.disabled=false}
  };
  d.onclose=()=>{form.reset();d.remove();done()};
  update();d.showModal();
};

window.relaySetup.nodes=(s,card,add)=>add(card,'small',s.operators?"Подключение узлов через Relay доступно":"Для подключения узлов обновите службу Relay.");
window.relaySetup.problem=code=>({
  refused:"Сервер отклонил соединение. Проверьте запуск службы Relay и доступ к порту.",
  timeout:"Сервер не ответил вовремя. Проверьте адрес, маршрут и правила сети.",
  network:"Не удалось подключиться к серверу. Проверьте адрес и сеть.",
  tls:"Ошибка TLS. Проверьте адрес, сертификат Relay и время на обоих устройствах.",
  key:"Relay отклонил вход. Проверьте ключ и разрешения.",
  alias:"Имя агента уже занято. Проверьте, не подключён ли другой экземпляр bfg с тем же именем.",
  protocol:"Сервер не открыл WebSocket. Проверьте порт и версию Relay.",
  disconnected:"Соединение с Relay прервалось."
})[code]||'';

window.relaySetup.instances=(info,instances,port,add)=>{
    add(info,'b',"Экземпляры ZeroAgent");
    for(const line of instances){
      const own=line.startsWith('http://'+port+'/');
      add(info,'p',(own?"Этот UI · ":'')+line);
    }
    if(instances.length>1)add(info,'p',"Телефон показывает версию агента, подключённого к Relay. Привязка зависит от папки запуска.");
  };
