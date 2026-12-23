// The ticket lives only in this dialog. No chat messages, storage or URL parameters.
window.operators=async(parent,id,request,el,load)=>{
  if(parent&&!parent.open||document.querySelector('.operators'))return;
  if(!document.querySelector('link[href="/operators.css"]'))
    document.head.append(Object.assign(document.createElement('link'),{rel:'stylesheet',href:'/operators.css'}));
  const [render,alerts]=await Promise.all([load('operatorNodes'),load('operatorAlerts')]);
  if(parent&&!parent.open||document.querySelector('.operators'))return;
  alerts(request);
  const abort=new AbortController();
  const d=el(document.body,'dialog','','palette prefs operators');
  d.setAttribute('aria-label','Узлы');
  d.onkeydown=e=>e.stopPropagation();
  let query=window.operatorTarget||'',offset=0;
  window.operatorTarget='';
  let secret='',timer,busy=false;
  d.onclose=()=>{abort.abort();secret='';clearTimeout(timer);d.remove()};
  const top=el(d,'header');
  el(top,'h2','Узлы');
  const button=(row,label,fn,primary=false)=>{
    const b=el(row,'button',label,primary?'primary':'');
    b.onclick=fn;return b;
  };
  button(top,'×',()=>d.close()).setAttribute('aria-label','Закрыть узлы');
  const alert=el(d,'p');
  alert.setAttribute('role','alert');
  const body=el(d,'div','','prefs-list');
  body.style.overflowWrap='anywhere';
  const controls=box=>{
    const row=el(box,'div','','prefs-actions');
    row.style.alignItems='center';
    return row;
  };
  const field=(title,value,placeholder,box=body)=>{
    const label=el(box,'label',title);
    const input=el(label,'input');
    input.value=value;input.placeholder=placeholder;input.autocomplete='off';input.spellcheck=false;
    return input;
  };
  const confirmation=(row,question,op)=>{
    row.replaceChildren();row.classList.add('node-confirm');
    el(row,'strong',question);
    const cancel=button(row,'Отмена',()=>call());
    button(row,'Подтвердить',()=>call(op));
    cancel.focus();
  };
  const ask=async name=>{
    await load('operatorTasks');
    if(d.open)window.operatorAsk(name,d,parent);
  };
  const display=({listen,failed,nodes,now,controller_version,invitation,total,limit,offset:start},focusList)=>{
    offset=start;
    body.replaceChildren();
    alert.textContent=failed?'Приём не запущен. Проверьте адрес и свободен ли порт.':'';
    if(invitation){
      secret=invitation;
      clearTimeout(timer);
      timer=setTimeout(()=>{secret='';if(d.open)call()},600000);
    }
    let bind;
    const reception=el(body,'div','','node-reception');
    if(listen){
      el(reception,'strong','Приём включён · '+listen);
      const row=controls(reception);
      button(row,'Остановить приём',()=>confirmation(row,'Остановить приём до перезапуска bfg?',{action:'stop',listen}));
    }else{
      const input=bind=field('Адрес и порт агента',failed||'0.0.0.0:7744','IP:порт',reception);
      el(reception,'p','0.0.0.0 — все IPv4-интерфейсы. Веб-интерфейс остаётся локальным.');
      const row=controls(reception);
      button(row,'Включить приём',()=>{
        const listen=input.value.trim();
        if(!listen)return input.focus();
        confirmation(row,'Слушать '+listen+'?',{action:'start',listen});
      },true);
    }
    const add=el(body,'div','','node-add');
    if(secret){
      el(add,'strong','Приглашение для одного узла');
      el(add,'p','Скачайте до закрытия окна. Срок 10 минут. Передайте файл защищённо. После подключения удалите обе копии.');
      const row=controls(add);
      const save=button(row,'Скачать приглашение',()=>{
        const url=URL.createObjectURL(new Blob([secret],{type:'text/plain'}));
        const a=document.createElement('a');
        a.href=url;a.download='bfg.invite';a.click();
        setTimeout(()=>URL.revokeObjectURL(url),2000);
      },true);
      button(row,'Готово',()=>{secret='';clearTimeout(timer);call()});
      save.focus();
    }else{
      const name=field('Имя нового узла','','Например, office-1',add);
      name.maxLength=48;
      const invite=()=>{
        if(!/^[a-zA-Z0-9_-]{1,48}$/.test(name.value)){
          alert.textContent='Используйте латинские буквы, цифры, дефис или подчёркивание.';
          name.focus();return;
        }
        call({action:'invite',name:name.value});
      };
      name.onkeydown=e=>{if(e.key==='Enter'){e.preventDefault();invite()}};
      const nav=controls(add);
      button(nav,'Создать приглашение',invite);
      button(nav,'Установить по SSH',async()=>{
        const open=await load('operatorInstall');
        if(d.open)open(d,id,request,el,listen,name.value,call,bind?.value.trim());
      },true);
    }
    const tools=controls(body);
    tools.classList.add('node-links');
    if(total&&!secret){
      const more=button(tools,'Добавить узел',()=>{
        const show=more.getAttribute('aria-expanded')==='false';
        more.setAttribute('aria-expanded',String(show));
        more.textContent=show?'Скрыть форму':'Добавить узел';
        if(show)add.querySelector('input').focus();
      },true);
      more.className+=' node-more';
      more.setAttribute('aria-expanded','false');
    }
    const open=async mode=>{
      const fleet=await load('operatorFleet');
      if(d.open)fleet({body,alert,controls,button,call,field,el,request,id,signal:abort.signal},mode);
    };
    button(tools,'Как подключить Оператор вручную',()=>open('help')).className='node-help';
    button(tools,'Групповое задание',()=>open());
    const bar=controls(body);
    bar.classList.add('node-search');
    const search=field('',query,'Поиск по имени узла',bar);
    search.setAttribute('aria-label','Поиск по имени узла');
    search.type='search';search.maxLength=48;
    const show=(skip,value=query)=>call({action:'list'},value,skip,true);
    const find=()=>show(0,search.value.trim());

    search.onkeydown=e=>{
      if(e.key==='Escape'){e.preventDefault();d.close()}
      if(e.key==='Enter'){e.preventDefault();find()}
    };
    search.onsearch=()=>{if(!search.value&&query)show(0,'')};
    button(bar,'Найти',find);
    if(query)button(bar,'Сбросить',()=>show(0,''));
    button(bar,'Обновить',()=>call());
    const nav=controls(body);
    nav.classList.add('node-count');
    el(nav,'strong','Узлы · '+(total>limit?(start+1)+'–'+(start+nodes.length)+' / ':'')+total).setAttribute('role','status');
    if(start)button(nav,'Назад',()=>show(start-limit));
    if(start+nodes.length<total)button(nav,'Далее',()=>show(start+limit));

    if(nodes.some(n=>n.last_seen!==null))el(body,'p','Для групп нужен доступ проекта.','node-hint');
    const upgrade=version=>{
      const i=controller_version?.findIndex((n,i)=>n!==version[i]);
      return i>=0&&controller_version[i]>version[i]&&controller_version.join('.');
    };
    render({body,el,controls,button,call,confirmation,open,ask},nodes,now,query,upgrade);
    if(nodes.length>10)button(controls(body),'↑ '+nav.firstChild.textContent,()=>search.focus());
    if(focusList){
      search.focus({preventScroll:true});
      if(d.scrollHeight-d.clientHeight<48)d.scrollTop=0;
      else search.parentElement.scrollIntoView({block:'start'});
    }
  };
  async function call(op={action:'list'},filter=query,skip=offset,focusList=false){
    if(busy)return;
    busy=true;body.inert=true;
    try{
      const data=await request({id,op,query:filter,offset:skip},abort.signal,'operators');
      if(!d.open)return;
      if(data.error){alert.textContent=data.error;return;}
      window.operatorAlerts?.(request);
      if(op.action==='revoke'){secret='';clearTimeout(timer)}
      body.inert=false;
      if(data.history){
        const [tasks]=await Promise.all([load('operatorTasks'),load('operatorFleet')]);
        if(d.open)tasks({body,alert,controls,button,call,confirmation,el,ask},op.name,op.binding,data);
      }else{
        query=filter;
        display(data,focusList);
      }
    }catch{alert.textContent='Проверьте адрес и порт. Если сеанс изменился, откройте настройки заново.'}
    finally{busy=false;body.inert=false}
  }
  d.showModal();
  await call();
};
