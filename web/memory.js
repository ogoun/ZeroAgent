// Separate request channel. No shared draft, event, chat command or browser storage.
window.memory=async (id,request,view,act,loadModule)=>{
  const post=data=>request({id,...data,run:view.run},undefined,'memory');
  const project=view==='bind';
  const queue=view==='queue';
  const history=view==='activity'||view.run;
  const state=await post({action:history?'activity':queue?'queue':project?'solutions':'info'});
  if(!document.getElementById('memory-style')){
    const link=document.createElement('link');
    link.id='memory-style';link.rel='stylesheet';link.href='./memory.css';
    document.head.append(link);
  }
  function add(parent,tag,text='',cls=''){
    const el=document.createElement(tag);
    el.className=cls;el.textContent=text;parent.append(el);return el;
  }
  if(history)return (await loadModule('memoryHistory'))(post,state,add,view.parent,view.sources);
  const d=add(document.body,'dialog','','palette zam');
  d.setAttribute('aria-label',queue?'Очередь памяти':project?'Решение проекта':'Подключение ZeroAIMemory');
  const top=add(d,'header');
  add(top,'h2',queue?'Очередь памяти':project?'Решение проекта':'ZeroAIMemory');
  const close=add(top,'button','×');
  close.setAttribute('aria-label','Закрыть настройки');
  close.onclick=()=>d.close();
  d.onclose=()=>d.remove();
  if(queue){
    const note=add(d,'p');
    note.setAttribute('role','status');
    const bar=add(d,'footer');
    const first=add(bar,'button','Обновить'),more=add(bar,'button','Далее'),retry=add(bar,'button','Отправить очередь','primary');
    const list=add(d,'section');
    function render(data){
      first.disabled=false;
      retry.disabled=!act||!data.pending;
      more.hidden=!data.next;
      more.disabled=false;
      more.onclick=()=>read(data.next);
      note.textContent=data.error||('Ожидают отправки '+data.pending+' · Ошибки '+data.failed+
        (data.overdue?' · ждут 30 дней и дольше '+data.overdue:'')+
        (data.high_volume?' · в очереди не менее 10 000 записей':'')+
        (data.failed?'. Повтор касается только ожидающих записей.':''));
      list.replaceChildren();
      for(const [key,date,failed,n,reason] of data.rows||[]){
        const row=add(list,'output','#'+key+' · '+date);
        add(row,'div',(failed?'Ошибка':'Ожидает')+' · Попыток '+n+(reason?' · '+reason:''),failed?'warn':'');
      }
      d.scrollTop=0;
    }
    async function read(after){
      first.disabled=more.disabled=retry.disabled=true;
      try{render(await post({action:'queue',after}))}
      catch{render({error:'Откройте настройки заново.'})}
    }
    first.onclick=()=>read();
    retry.onclick=async()=>{
      retry.disabled=true;
      try{await act(id,'reply','/memory retry');d.close()}
      catch{note.textContent='Откройте настройки заново.'}
    };
    render(state);
    d.showModal();
    return;
  }
  if(project){
    if(state.binding){
      add(d,'h3',state.binding[1]);
      add(d,'output',state.binding[0]);
      add(d,'p','Из файла .zeroaimemory/solution.toml. Доступ на сервере не проверялся.');
      d.showModal();
      return;
    }
    const skip=add(d,'button','Работать без памяти');
    skip.onclick=()=>choose('/memory off');
    if(state.error){
      add(d,'p',state.error);
      d.showModal();
      return;
    }
    const list=state.solutions;
    add(d,'p',list.length?'Выберите решение для текущей папки.':
      'Нет доступных решений. Можно создать новое при наличии прав.');
    const search=add(add(d,'label','Поиск по названию или идентификатору'),'input');
    search.type='search';
    const select=add(d,'select');
    select.setAttribute('aria-label','Доступные решения');
    select.size=5;
    add(d,'p','Файл привязки в текущей папке · .zeroaimemory/solution.toml');
    const note=add(d,'output');
    const actions=add(d,'footer');
    actions.append(skip);
    const create=add(actions,'button','Создать новое');
    const link=add(actions,'button','Привязать','primary');
    async function choose(text){
      if(skip.disabled)return;
      skip.disabled=true;
      try{await act(id,'reply',text);d.close()}
      catch{add(d,'p','Откройте настройки заново.');skip.disabled=false}
    }
    const refresh=()=>{
      link.disabled=!select.value;
      note.textContent=select.value||(select.length?'':'Нет совпадений');
    };
    search.oninput=()=>{
      select.replaceChildren();
      for(const [key,name] of list){
        if((name+' '+key).toLowerCase().includes(search.value.trim().toLowerCase())){
          add(select,'option',name+' · '+key.slice(0,8)).value=key;
        }
      }
      select.selectedIndex=-1;
      refresh();
    };
    select.onchange=refresh;
    link.onclick=()=>choose('/memory bind '+select.value);
    create.onclick=()=>choose('/memory init');
    if(list.length)search.oninput();
    else search.parentElement.hidden=link.hidden=select.hidden=true;
    d.showModal();
    if(list.length)search.focus();
    return;
  }
  add(d,'p','Выбранный доступ к памяти сохранится для доверенной папки после подтверждения.');
  const url=add(add(d,'label','Адрес сервера'),'input');
  url.type='url';url.placeholder='https://memory.example.org';url.autocomplete='off';
  url.value=state.url||'';url.maxLength=1024;url.spellcheck=false;
  const warning=add(d,'p','HTTP передаёт токен без шифрования. Используйте только доверенную сеть.','warn');
  const secret=add(add(d,'label','Токен агента'),'input');
  secret.type='password';secret.autocomplete='new-password';secret.spellcheck=false;
  secret.maxLength=4096;secret.autocapitalize='none';
  const help=add(d,'p');
  const account=add(d,'a','Выпустить токен в ZeroAIMemory ↗','ok');
  account.target='_blank';account.rel='noopener noreferrer';
  const machine=add(add(d,'label','Имя компьютера'),'input');
  machine.placeholder='Автоматически';machine.autocomplete='off';
  machine.value=state.machine||'';
  const access=add(add(d,'label','Доступ к памяти проекта'),'select');
  if(view==='project')access.parentElement.hidden=true;
  for(const [key,text] of [['read','Только чтение'],['hints','Подсказки'],['full','Полный доступ'],['off','Только подключить сервер']])add(access,'option',text).value=key;
  access.value=state.access||'read';
  const holder=add(d,'label','','remember');
  const remember=add(holder,'input');
  remember.type='checkbox';remember.checked=state.canRemember && state.remember;
  holder.append('Запомнить в Windows');
  holder.hidden=!state.canRemember;
  const note=add(d,'p');
  const status=add(d,'output');
  status.setAttribute('role','status');
  const actions=add(d,'footer');
  const forget=add(actions,'button','Отключить','forget');
  forget.hidden=!state.remember&&!state.configured;
  const test=add(actions,'button','Проверить');
  const save=add(actions,'button','Подключить','primary');
  let busy=false,confirm=false;
  const controls=[url,secret,machine,access,remember,test,save,forget,close];
  function update(){
    confirm=false;
    forget.textContent='Отключить';
    status.textContent='';
    warning.hidden=!/^http:/i.test(url.value.trim());
    account.hidden=true;account.removeAttribute('href');
    try{
      const u=new URL(url.value.trim());
      if(/^https?:$/.test(u.protocol)&&!u.username&&!u.password&&!/[\\?#\s]|zam_/i.test(url.value.trim())&&!/^\/api(\/|$)/.test(u.pathname)){
        account.href=u.href.replace(/\/+$/,'')+'/#/account';
        account.hidden=false;
      }
    }catch{}
    const same=state.configured&&url.value.trim().replace(/\/+$/,'')===state.url;
    secret.placeholder=same?'Введите для замены':'Вставьте токен агента';
    help.textContent=same?'Для замены введите новый токен.':
      state.configured?'Для другого адреса нужен новый токен.':'Токен не попадёт в чат.';
    note.textContent=remember.checked?'Данные будут зашифрованы на этом компьютере.':
      state.remember?'Сохранённое подключение будет удалено. Новое действует до выхода из bfg.':
      'До выхода из bfg. Перезагрузка вкладки не прервёт подключение.';
    save.disabled=test.disabled=!url.value.trim()||(!same&&!secret.value.trim());
  }
  async function submit(action){
    if(busy)return;
    if(action==='forget'&&!confirm){
      confirm=true;
      forget.textContent='Да, отключить';
      status.textContent='Отключить память в этом окне и удалить сохранённое подключение?';
      return;
    }
    busy=true;
    controls.forEach(c=>c.disabled=true);
    status.className='';
    status.textContent=action==='forget'?'Отключаем…':'Проверяем подключение…';
    let message='',detail='';
    try{
      const data=await post(action==='forget'?{action}:
        {action,url:url.value.trim(),machine:machine.value,token:secret.value.trim(),remember:remember.checked,access:view==='project'?'project':access.value});
      if(!data.ok)message=data.error;
      else if(action!=='test'){d.close();return;}
      else if(data.missing)message=data.detail;
      else detail=data.detail;
    }catch{message='Не удалось применить настройки. Закройте окно и проверьте текущее подключение.';}
    finally{
      busy=false;
      controls.forEach(c=>c.disabled=false);
      update();
      status.className=message?'warn':'ok';
      status.textContent=message||detail;
    }
  }
  d.oninput=e=>{
    if(e.target===url){secret.value='';access.value='read'}
    update();
  };
  test.onclick=()=>submit('test');
  save.onclick=()=>submit('save');
  forget.onclick=()=>submit('forget');
  d.oncancel=e=>{if(busy)e.preventDefault()};
  d.onclose=()=>{secret.value='';d.remove()};
  update();
  if(state.broken)status.textContent='Не удалось открыть сохранённое подключение. Введите данные заново.';
  else if(state.url&&!state.enabled)status.textContent='В конфигурации память выключена. Подключение включит её для веб-интерфейса.';
  d.showModal();
  (url.value?secret:url).focus();
};
