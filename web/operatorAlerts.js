// Owner-only. This message never enters the conversation, event log or storage.
const labels={
  recovery_unverified:'срочно проверьте восстановление сервиса',
  ports_changed:'изменились TCP-порты',
  scheduled_failed:'ошибка задания по расписанию',
  remaining:'остались обновления',
  reboot:'требуется перезагрузка'
};
let timer,current,button,request,observer;
function render(message,target){
  const footer=document.querySelector('.workspace > footer');
  if(!footer || !message){
    observer?.disconnect();
    button?.remove();
    button=null;
    return;
  }
  if(!button?.isConnected){
    button=document.createElement('button');
    button.type='button';
    button.setAttribute('aria-label','Предупреждения Оператора');
    const text=document.createElement('span');
    text.setAttribute('role','alert');
    button.append(text);
    Object.assign(button.style,{width:'100%',textAlign:'left',overflowWrap:'anywhere',fontWeight:'600',maxHeight:'5em',overflow:'auto'});
    const nodes=document.getElementById('operators-panel');
    const sync=()=>{
      button.disabled=nodes.disabled;
      button.title=nodes.disabled?'Откройте проект и дождитесь завершения задачи':'Открыть узлы';
    };
    observer?.disconnect();
    observer=new MutationObserver(sync);
    observer.observe(nodes,{attributes:true,attributeFilter:['disabled']});
    sync();
    button.onclick=()=>{window.operatorTarget=button.node;nodes.click()};
    footer.prepend(button);
  }
  button.node=target;
  if(button.textContent!==message)button.firstChild.textContent=message;
}
async function refresh(){
  clearTimeout(timer);
  current?.abort();
  const controller=current=new AbortController();
  if(!sessionStorage.getItem('zeroagent')){
    render('');
    return;
  }
  try{
    const rows=await request({},AbortSignal.any([controller.signal,AbortSignal.timeout(10000)]),'operator-alerts');
    if(current!==controller)return;
    let target;
    const items=Object.entries(rows).flatMap(([name,reasons])=>{
      const messages=reasons.map(r=>labels[r]).filter(Boolean);
      if(!messages.length)return [];
      target=name;
      return [name+' · '+messages.join(', ')];
    });
    for(const card of document.querySelectorAll('.node-reboot')){
      if(!rows[card.dataset.name]?.includes('reboot'))card.remove();
    }
    render(items.length?'⚠ Узлы · '+items.join(' · ')+' ↗':'',items.length===1?target:'');
  }catch{
    if(current===controller)render('⚠ Не удалось проверить состояние узлов. Открыть узлы ↗');
  }finally{
    if(current===controller)timer=setTimeout(refresh,30000);
  }
}
window.operatorAlerts=read=>{
  if(!request)document.addEventListener('visibilitychange',()=>{if(!document.hidden)refresh()});
  request=read;
  refresh();
};

// Display the update that actually raised the notice. Dismissal is scoped to
// this enrollment and receipt, even if another update finishes mid-dialog.
window.operatorReboot=(card,{name,binding,reboot:r,details:{inventory}},el,button,call,focus)=>{
  if(!r||r.dismissed||r.status==='clear')return;
  const box=el(card,'div','','node-reboot');
  box.dataset.name=name;
  el(box,'strong','Обновление №'+r.id+' · '+new Date(r.at*1000).toLocaleString('ru-RU'));
  el(box,'p',r.status==='required'?'Система запрашивает перезагрузку.':r.status==='unknown'?'Не удалось проверить, нужна ли ещё перезагрузка.':'При установке требовалась перезагрузка');
  if(['debian','ubuntu','windows'].includes(inventory.platform)&&inventory.console==='confirm')
    el(box,'p','Когда система перестанет требовать перезагрузку, предупреждение исчезнет автоматически.');
  button(box,'Скрыть уведомление',()=>call({action:'dismiss_reboot',name,binding,update:r.id}));
  if(focus)box.scrollIntoView({block:'center'});
};
