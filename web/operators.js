// The ticket lives only in this dialog. No chat messages, storage or URL parameters.
import {button,controls,receiverStatus} from './viewMode.js';
window.operators=async(parent,id,request,el,load)=>{
  if(parent&&!parent.open||document.querySelector('.operators'))return;
  if(!document.querySelector('link[href="/operators.css"]'))
    document.head.append(Object.assign(document.createElement('link'),{rel:'stylesheet',href:'./operators.css'}));
  const [render,alerts,directory]=await Promise.all([load('operatorNodes'),load('operatorAlerts'),load('operatorDirectory'),load('operatorRoute')]);
  if(parent&&!parent.open||document.querySelector('.operators'))return;
  alerts(request);
  const abort=new AbortController();
  const d=el(document.body,'dialog','','palette prefs operators');
  d.setAttribute('aria-label','Узлы');
  d.onkeydown=e=>e.stopPropagation();
  const state={view:{},selected:new Set()};
  let query=window.operatorTarget||'',offset=0;
  window.operatorTarget='';
  let secret='',timer,busy=false;
  d.onclose=()=>{abort.abort();secret='';clearTimeout(timer);d.remove()};
  const top=el(d,'header');
  el(top,'h2','Узлы');

  button(top,'×',()=>d.close()).setAttribute('aria-label','Закрыть узлы');
  const alert=el(d,'p');
  alert.setAttribute('role','alert');
  const body=el(d,'div','','prefs-list');
  body.style.overflowWrap='anywhere';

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
  const display=(data,focusList)=>{
    const {listen,failed,nodes,now,controller_version,invitation,total,limit,offset:start}=data;
    offset=start;
    body.replaceChildren();
    alert.textContent=failed?'Приём не запущен. Проверьте адрес и свободен ли порт.':'';
    if(invitation){
      secret=invitation;
      clearTimeout(timer);
      timer=setTimeout(()=>{secret='';if(d.open)call()},600000);
    }
    window.operatorRoute.history(body,data,el);
    const tools=controls(body);
    if(data.read_only){
      receiverStatus(tools,listen);
    }else{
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
          if(d.open)open(d,id,request,el,listen,name.value,call,bind?.value.trim(),data.relays);
        },true);
      }
      body.append(tools);
      tools.classList.add('node-links');
      if((data.all??total)&&!secret){
        const more=button(tools,'Добавить узел',()=>{
          const show=more.getAttribute('aria-expanded')==='false';
          more.setAttribute('aria-expanded',String(show));
          more.textContent=show?'Скрыть форму':'Добавить узел';
          if(show)add.querySelector('input').focus();
        },true);
        more.className+=' node-more';
        more.setAttribute('aria-expanded','false');
      }
    }
    const open=async mode=>{
      const fleet=await load('operatorFleet');
      if(d.open)fleet({body,alert,controls,button,call,field,el,request,id,signal:abort.signal,groups:data.groups,group:state.view.group},mode);
    };
    if(!data.read_only){
      button(tools,'Как подключить Оператор вручную',()=>open('help')).className='node-help';
      button(tools,'Групповое задание',()=>open());
    }
    const {search,nav,manage,rename}=directory({state,data,body,alert,controls,button,call,field,el,query,open});
    const upgrade=version=>{
      const i=controller_version?.findIndex((n,i)=>n!==version[i]);
      return i>=0&&controller_version[i]>version[i]&&controller_version.join('.');
    };
    render({body,el,controls,button,call,confirmation,open,ask,manage,rename,readOnly:data.read_only},nodes,now,query,upgrade,data.all>0);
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
      const data=await request({id,op,query:filter,offset:skip,view:state.view},abort.signal,'operators');
      if(!d.open)return;
      if(data.error){
        if(op.action==='rename')return data.error;
        alert.textContent=op.action==='manage'?'Проверьте название группы и обновите список. Состав или настройки могли измениться.':data.error;
        alert.scrollIntoView({block:'center'});return;
      }
      if(op.action==='manage'){
        state.selected.clear();
        if(state.view.group && !Object.hasOwn(data.groups,state.view.group)){
          delete state.view.group;
          busy=false;return await call({action:'list'},filter,0);
        }
      }
      window.operatorAlerts?.(request);
      if(op.action==='revoke'){secret='';clearTimeout(timer)}
      body.inert=false;
      if(data.history){
        const [tasks]=await Promise.all([load('operatorTasks'),load('operatorFleet')]);
        if(d.open)tasks({body,alert,controls,button,call,confirmation,el,ask},op.name,op.binding,data);
      }else{
        query=filter;
        display(data,focusList);
        if(op.action==='rename'){
          const index=data.nodes.findIndex(n=>n.binding===op.binding);
          const title=body.querySelectorAll('.node-title strong')[index];
          if(title){title.tabIndex=-1;title.focus();title.scrollIntoView({block:'center'})}
        }
      }
    }catch{alert.textContent='Проверьте адрес и порт. Если сеанс изменился, откройте настройки заново.'}
    finally{busy=false;body.inert=false}
  }
  d.showModal();
  await call();
};
