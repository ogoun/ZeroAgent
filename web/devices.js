let timer,dialog,last='',pending=false,request,load,seq=0,proposal;
function add(root,tag,text=''){
  const node=document.createElement(tag);node.textContent=text;root.append(node);return node;
}
function btn(root,name,fn){
  const b=add(root,'button',name);
  b.type='button';
  b.onclick=fn;
  return b;
}
function row(parent){
  const el=add(parent,'div');el.className='r-row';return el;
}
async function refresh(op='status',id,client){
  const n=++seq;
  try{
    const data=await request({op,id,client},null,'relay');
    if(n===seq)draw(data.services,data.instances||[],data.port);
  }catch{
    if(n!==seq)return;
    if(dialog)dialog.querySelector(':scope > [role=status]').textContent="Не удалось обновить Relay. Проверьте подключение.";
    clearTimeout(timer);
    if(dialog||last)timer=setTimeout(()=>refresh(),3000);
  }
}
function draw(services,instances,port){
  clearTimeout(timer);
  if(dialog)dialog.querySelector(':scope > [role=status]').textContent='';
  if(dialog||services.length)timer=setTimeout(()=>refresh(),3000);
  const state=JSON.stringify([services,instances]);
  if(state===last)return;
  last=state;
  const banner=document.querySelector('#relay-codes');
  banner.replaceChildren();
  for(const s of services)if(s.code){
    const bar=row(banner);
    add(bar,'b','Relay · '+s.alias+' · '+(s.url||s.channel));
    add(bar,'strong',s.code);
    add(bar,'span',"Только для вашего устройства. Код даёт управление сеансом.");
    btn(bar,"Отклонить",()=>refresh('dismiss',s.id));
  }
  if(!dialog||pending)return;
  const box=dialog.querySelector('section');
  box.replaceChildren();
  if(instances.length){
    const info=add(box,'article');
    load('relaySetup').then(module=>module.instances(info,instances,port,add));
  }
  if(!services.length)add(box,'p',"Нет подключённых Relay. Установите службу или добавьте существующую.");
  for(const s of services){
    const card=add(box,'article');
    const top=row(card);
    add(top,'b',s.alias);
    add(top,'span',s.online?"На связи":s.problem?"Нет связи":"Подключение к Relay…");
    if(s.url){
      const link=add(card,'a',s.url);
      link.href=s.url+'/?agent='+s.alias;link.target='_blank';link.rel='noopener noreferrer';
    }else add(card,'span',"Домен задаётся в Traefik");
    if(s.channel)add(card,'span',"Подключение агента"+' · '+s.channel);
    if(s.problem==='newer')add(card,'p',"Relay обслуживает более новая версия bfg из этой папки.");
    else if(!s.online&&s.problem){
      const note=add(card,'p',"bfg повторит подключение автоматически.");
      note.setAttribute('role','status');
      load('relaySetup').then(module=>{
        if(note.isConnected)note.textContent=module.problem(s.problem)+' '+note.textContent;
      }).catch(()=>{});
    }
    if(s.certificate)add(card,'span',{
      pending:"Relay получает сертификат HTTPS…",
      loaded:"Сертификат HTTPS загружен",
      retrying:"Relay повторит запрос сертификата. Проверьте DNS и проброс TCP 443.",
      cache_error:"Ошибка сертификата. Проверьте права на relay-tls и место на диске."
    }[s.certificate]||'');
    if(s.code){
      add(card,'strong',s.code);
      add(card,'p',"Код действует пять минут. Устройство получит доступ к диалогу и подтверждениям.");
      btn(card,"Отклонить",()=>refresh('dismiss',s.id));
    }
    const change=(op,c)=>{if(confirm(op==='reset'?"Потребовать новый код для входа?":c?"Удалить устройство и закрыть его доступ?":"Отключить этот агент и удалить доступ всех его клиентов? Служба останется на сервере."))refresh(op,s.id,c?.id)};
    add(card,'h3',"Устройства"+' · '+s.clients.length);
    for(const c of s.clients){
      const line=row(card);
      add(line,'span',c.name+' · '+new Date(1000*c.created).toLocaleString()+' · '+(c.online?"На связи":c.active?"Запомнено":"Нужен код"));
      const reset=c.active&&btn(line,"Сбросить сеанс",()=>change('reset',c));
      const remove=btn(line,"Удалить",()=>change('remove',c));
      if(proposal?.device && proposal.device===c.ref){
        const action=proposal.propose==='reset'?reset:remove;
        if(action){
          action.className='primary';
          line.scrollIntoView({block:'nearest'});
        }
      }
    }
    const tools=row(card);
    if(s.clients.length)btn(tools,"Сбросить все сеансы",()=>change('reset'));
    btn(tools,"Ключ для другого агента",async()=>{
      if(confirm("Ключ позволяет подключать агенты к этому Relay. Скопируйте его только на доверенный компьютер.")){
        const key=await request({op:'key',id:s.id},null,'relay');
        prompt("Ключ Relay",key.key);
      }
    });
    btn(tools,"Отключить",()=>change('remove'));
    if(s.online)load('relaySetup').then(module=>module.nodes(s,card,add));
    if(s.ssh&&!s.operators)btn(tools,"Обновить службу",()=>setup({...s,upgrade:true}));
    if(s.ssh)btn(tools,"Удалить службу",()=>setup(s));
  }
}
async function setup(s){
  const parent=dialog;
  const init=await load('relaySetup');
  if(parent!==dialog)return;
  pending=true;
  init({parent,s,add,btn,row,request,done:()=>{pending=false;last='';refresh()}});
}
window.devices=(_,api,watch,__,loader)=>{
  request=api;load=loader;
  if(!document.getElementById('relay-style'))document.head.append(Object.assign(document.createElement('link'),{id:'relay-style',rel:'stylesheet',href:'./relay.css'}));
  if(watch!==true&&!dialog){
    proposal=watch;
    const d=dialog=add(document.body,'dialog');
    d.className='palette relay';d.setAttribute('aria-label','Relay');
    const top=row(d);
    add(top,'h2','Relay');
    btn(top,"Добавить Relay",()=>setup()).className='primary';
    btn(top,'×',()=>d.close()).setAttribute('aria-label',"Закрыть");
    add(d,'section');
    add(d,'p').setAttribute('role','status');
    d.onclose=()=>{d.remove();dialog=null;pending=false};
    last='';d.showModal();
  }
  refresh();
};
