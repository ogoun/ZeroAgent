// Read the current source on click. Markdown rendering may lag behind the stream,
// and its controls and highlighted code are not part of the assistant's reply.
export function copyReply(label,source){
  const button=document.createElement('button');
  button.type='button';
  const ns='http://www.w3.org/2000/svg';
  const icon=document.createElementNS(ns,'svg');
  const path=document.createElementNS(ns,'path');
  icon.setAttribute('viewBox','0 0 24 24');
  icon.setAttribute('width','18');
  icon.setAttribute('height','18');
  icon.setAttribute('aria-hidden','true');
  path.setAttribute('fill','none');
  path.setAttribute('stroke','currentColor');
  path.setAttribute('stroke-width','1.8');
  path.setAttribute('stroke-linejoin','round');
  path.setAttribute('stroke-linecap','round');
  icon.append(path);
  button.append(icon);
  const status=document.createElement('small');
  status.role='status';
  label.append(button,status);
  let timer,pending=false;
  function reset(){
    status.textContent='';
    button.title='Копировать ответ';
    button.setAttribute('aria-label',button.title);
    path.setAttribute('d','M10 8h9q2 0 2 2v9q0 2-2 2h-9q-2 0-2-2v-9q0-2 2-2ZM15 5V4q0-1-2-1H5q-2 0-2 2v8q0 2 2 2');
  }
  reset();
  button.onclick=async()=>{
    if(pending)return;
    pending=true;
    clearTimeout(timer);
    reset();
    try{
      await navigator.clipboard.writeText(source());
      path.setAttribute('d','M4 13l5 5L20 6');
      status.textContent=button.title='Скопировано';
    }catch{
      status.textContent='Не удалось скопировать. Проверьте доступ к буферу обмена.';
    }finally{
      pending=false;
      if(button.isConnected)timer=setTimeout(reset,3000);
    }
  };
  return ()=>{clearTimeout(timer);button.remove();status.remove()};
}
