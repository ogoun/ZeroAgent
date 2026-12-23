// Owner-only. This message never enters the conversation, event log or storage.
const labels={
  ports_changed:'изменились TCP-порты',
  scheduled_failed:'ошибка задания по расписанию',
  remaining:'остались обновления',
  reboot:'требуется перезагрузка'
};
let timer,current,button,request,observer;
function render(message){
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
    button.onclick=()=>nodes.click();
    footer.prepend(button);
  }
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
    const items=Object.entries(rows).flatMap(([name,reasons])=>{
      const messages=reasons.map(r=>labels[r]).filter(Boolean);
      return messages.length?[name+' · '+messages.join(', ')]:[];
    });
    render(items.length?'⚠ Узлы · '+items.join(' · ')+' ↗':'');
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
