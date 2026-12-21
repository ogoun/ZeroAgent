// Read saved /study reports on demand. No paths or study text enter the dialogue.
window.fileStudies=async({dialog,add,button,message,time,fetchData,loadModule,request})=>{
  const box=add(document.body,'dialog','','explorer fx-replay');
  box.setAttribute('aria-label','Сверка источников');
  const top=add(box,'div','','fx-top');
  add(top,'strong','Отчёты проекта');
  button(top,'×','Закрыть отчёты (Esc)',()=>box.close(),'fx-close');
  const body=add(box,'div','','fx-body'), list=add(body,'div','','fx-card');
  const controller=new AbortController(), {signal}=controller;
  let current,url,active;
  dialog.addEventListener('close',()=>box.close(),{signal});
  function back(){
    if(!current)return;
    current.abort();
    current=null;
    if(url)URL.revokeObjectURL(url);
    active.remove();
    body.hidden=false;
    list.querySelector('[aria-expanded=true]')?.focus();
    list.querySelector('[aria-expanded=true]')?.removeAttribute('aria-expanded');
  }
  box.onclose=()=>{controller.abort();back();box.remove()};
  box.oncancel=e=>{if(current){e.preventDefault();back()}};
  box.showModal();
  const wait=message(list,'Ищу отчёты…');
  let data;
  try{data=await fetchData('studies','',signal)}catch{}
  if(!box.open)return;
  wait.remove();
  if(!data?.rows)return message(list,'Проверьте доступ и доверие к проекту.');
  if(!data.rows.length){
    add(list,'h2','Пока нет отчётов');
    add(list,'p','Подготовьте файл JSONL с полями source и text. Введите в задаче команду с именем файла и полями для проверки.');
    add(list,'code','/study specs.jsonl | Срок | Нагрузка');
    return;
  }
  add(list,'p','Отчёты /study из этого проекта. Сверка находит совпадения и расхождения в тексте источников.');
  if(data.limited)add(list,'small','Показаны последние 80 каталогов.');
  for(const item of data.rows){
    const row=add(list,'div','','fx-point');
    const info=add(row,'div');
    add(info,'time',time(item.at));
    add(info,'strong','Проверено '+item.used+' из '+item.total);
    add(info,'code',item.id);
    const open=button(row,'Открыть','',()=>preview(open,item));
  }
  async function preview(open,item){
    open.setAttribute('aria-expanded','true');
    current=new AbortController();
    const {signal}=current;
    body.hidden=true;
    active=add(box,'div','','fx-main fx-study');
    const bar=add(active,'div','','fx-count');
    button(bar,'← К списку','',back).focus();
    const stage=add(active,'div','','fx-stage');
    stage.tabIndex=0;
    const pending=message(stage,'Читаю отчёт…');
    let result;
    try{result=await fetchData('studies',item.id,signal)}catch{}
    if(signal.aborted || !box.open)return;
    if(!result?.text){
      pending.textContent='Отчёт недоступен. Проверьте доверие к проекту, формат и размер файла до 2 МиБ.';
      return;
    }
    pending.remove();
    const blob=new Blob([result.text],{type:'text/markdown;charset=utf-8'});
    url=URL.createObjectURL(blob);
    const link=add(bar,'a','Скачать Markdown','fx-link');
    link.download='study-'+item.id+'.md';
    link.href=url;
    if(blob.size<=256*1024)try{
      const markdown=await loadModule('markdown');
      if(!signal.aborted)markdown(add(stage,'div'),request,result.text,loadModule);
      return;
    }catch{}
    add(stage,'pre',result.text);
  }
};
