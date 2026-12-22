// The ticket lives only in this dialog. No chat messages, storage or URL parameters.
window.operators=async(parent,id,request,el,load)=>{
  if(parent&&!parent.open||document.querySelector('.operators'))return;
  load('operatorAlerts').then(show=>show(request)).catch(()=>{});
  const abort=new AbortController();
  const d=el(document.body,'dialog','','palette prefs operators');
  d.setAttribute('aria-label','Узлы');
  d.onkeydown=e=>e.stopPropagation();
  let query='',offset=0;
  let secret='',timer,busy=false;
  d.onclose=()=>{abort.abort();secret='';clearTimeout(timer);d.remove()};
  const top=el(d,'header');
  el(top,'h2','Узлы');
  const button=(row,label,fn,primary=false)=>{
    const b=el(row,'button',label,primary?'primary':'');
    b.onclick=fn;return b;
  };
  button(top,'×',()=>d.close()).setAttribute('aria-label','Закрыть узлы');
  el(d,'p','Оператор сам подключается к этому серверу bfg.');
  const alert=el(d,'p');
  alert.setAttribute('role','alert');
  const body=el(d,'article','','prefs-list');
  body.style.overflowWrap='anywhere';
  const controls=box=>{
    const row=el(box,'div','','prefs-actions');
    row.style.alignItems='center';
    return row;
  };
  const field=(title,value,placeholder)=>{
    const label=el(body,'label',title);
    const input=el(label,'input');
    input.value=value;input.placeholder=placeholder;input.autocomplete='off';input.spellcheck=false;
    return input;
  };
  const confirmation=(row,question,op)=>{
    row.replaceChildren();
    el(row,'strong',question);
    const cancel=button(row,'Отмена',()=>call());
    button(row,'Подтвердить',()=>call(op));
    cancel.focus();
  };
  const display=({listen,nodes,now,invitation,total,limit,offset:start},address,focusList)=>{
    offset=start;
    body.replaceChildren();
    alert.textContent='';
    if(invitation){
      secret=invitation;
      clearTimeout(timer);
      timer=setTimeout(()=>{secret='';if(d.open)call()},600000);
    }
    let bind;
    if(listen){
      el(body,'strong','Приём включён · '+listen);
      const row=controls(body);
      button(row,'Остановить приём',()=>confirmation(row,'Отключить узлы до следующего запуска приёма?',{action:'stop',listen}));
    }else{
      const input=bind=field('Адрес и порт агента',address||'0.0.0.0:7744','IP:порт');
      el(body,'p','0.0.0.0 принимает Операторов на всех интерфейсах IPv4. Веб-интерфейс остаётся локальным.');
      const row=controls(body);
      button(row,'Включить приём',()=>{
        const listen=input.value.trim();
        if(!listen)return input.focus();
        confirmation(row,'Слушать '+listen+'?',{action:'start',listen});
      },true);
    }
    if(secret){
      el(body,'strong','Приглашение для одного узла');
      el(body,'p','Скачайте до закрытия окна. Срок 10 минут. Передайте файл защищённо. После подключения удалите обе копии.');
      const row=controls(body);
      const save=button(row,'Скачать приглашение',()=>{
        const url=URL.createObjectURL(new Blob([secret],{type:'text/plain'}));
        const a=document.createElement('a');
        a.href=url;a.download='bfg.invite';a.click();
        setTimeout(()=>URL.revokeObjectURL(url),2000);
      },true);
      button(row,'Готово',()=>{secret='';clearTimeout(timer);call()});
      save.focus();
    }else{
      const name=field('Имя нового узла','','Например, office-1');
      name.maxLength=48;
      const invite=()=>{
        if(!/^[a-zA-Z0-9_-]{1,48}$/.test(name.value)){
          alert.textContent='Используйте латинские буквы, цифры, дефис или подчёркивание.';
          name.focus();return;
        }
        call({action:'invite',name:name.value});
      };
      name.onkeydown=e=>{if(e.key==='Enter'){e.preventDefault();invite()}};
      const nav=controls(body);
      button(nav,'Создать приглашение',invite,true);
      button(nav,'Установить по SSH',async()=>{
        const open=await load('operatorInstall');
        if(d.open)open(d,id,request,el,listen,name.value,call,bind?.value.trim());
      });
    }
    const tools=controls(body);
    const open=async mode=>{
      const fleet=await load('operatorFleet');
      if(d.open)fleet({body,alert,controls,button,call,field,el,request,id,signal:abort.signal},mode);
    };
    button(tools,'Как подключить Оператор вручную',()=>open('help'));
    button(tools,'Групповое задание',()=>open());
    const search=field('Поиск по имени узла',query,'');
    search.type='search';search.maxLength=48;
    const bar=controls(body);
    const show=(skip,value=query)=>call({action:'list'},value,skip,true);
    const find=()=>show(0,search.value.trim());
    bar.style.marginTop='8px';
    search.onkeydown=e=>{
      if(e.key==='Escape'){e.preventDefault();d.close()}
      if(e.key==='Enter'){e.preventDefault();find()}
    };
    search.onsearch=()=>{if(!search.value&&query)show(0,'')};
    button(bar,'Найти',find);
    if(query)button(bar,'Сбросить',()=>show(0,''));
    button(bar,'Обновить',()=>call());
    const nav=controls(body);
    el(nav,'strong','Узлы · '+(total>limit?(start+1)+'–'+(start+nodes.length)+' / ':'')+total).setAttribute('role','status');
    if(start)button(nav,'Назад',()=>show(start-limit));
    if(start+nodes.length<total)button(nav,'Далее',()=>show(start+limit));

    for(const node of nodes){
      const row=controls(body),name=node.name,binding=node.binding;
      el(row,'strong',name);
      const seconds=now-node.last_seen;
      el(row,'small',node.expires?(node.expires<=now?'Истекло':'Ожидает подключения'):
        node.last_seen===null?'Ожидает ответа':seconds<45?'На связи':seconds<60?'Ответ менее минуты назад':'Ответ '+Math.floor(seconds/60)+' мин назад').style.marginRight='auto';
      if(node.last_seen!==null){
        el(row,'small',[node.details.inventory.platform,...node.details.tags].join(' · '));
        button(row,'Задания',()=>call({action:'tasks',name,binding}));
        button(row,'Метки',()=>open(node));
      }
      if(node.last_seen!==null&&(node.trusted||node.assigned)){
        const enabled=!node.assigned;
        const label=enabled?'Дать доступ проекту':'Убрать доступ проекта';
        button(row,label,()=>confirmation(row,label+' · '+name+'? '+(enabled?'Агент увидит имя, ОС, метки и названия сценариев. Действия по подтверждению.':'Групповые расписания проекта будут отменены.'),{action:'assign',name,binding,enabled}));
        if(!enabled&&!node.enabled)el(row,'small','Доверие изменилось');
      }
      button(row,'Отозвать',()=>confirmation(row,'Отозвать доступ для '+name+'?',{action:'revoke',name,binding}));
    }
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
        const tasks=await load('operatorTasks');
        if(d.open)tasks({body,alert,controls,button,call,confirmation,el},op.name,op.binding,data);
      }else{
        query=filter;
        display(data,op.action==='stop'?undefined:op.listen,focusList);
      }
    }catch{alert.textContent='Проверьте адрес и порт. Если сеанс изменился, откройте настройки заново.'}
    finally{busy=false;body.inert=false}
  }
  d.showModal();
  await call();
};
