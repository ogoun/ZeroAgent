// Lazy view for project memory. A new expansion always rechecks permissions.
window.fileNotes=async({dialog,parent,path,add,button,message,load,loadModule,fetchData,request,act,currentId},memory,refs,active)=>{
  await records();
  async function records(){
    const pending=message(refs,'Ищу связи в ZeroAIMemory…');
    const data=await load('references',path);
    if(!data || !active())return;
    pending.remove();
    if(!data.rows){
      add(refs,'p',data.message||'Записи недоступны');
      if(act)button(refs,'Настройки памяти','',async()=>{
        try{
          const setup=await loadModule('memory');
          if(!parent.isConnected || !active())return;
          memory.click();
          await setup(currentId(),request,'setup',act,loadModule);
        }catch{message(parent,'Настройки доступны между задачами.')}
      },'fx-link');
      return;
    }
    if(!data.rows.length)return message(refs,'У этого файла нет доступных записей в индексе памяти.');
    const labels={n:'Заметка',i:'Вывод',c:'Изменение',k:'Задача',q:'Вопрос',t:'Термин',r:'Выпуск',w:'Идея'};
    add(refs,'p','ZeroAIMemory · до пяти записей по точному пути');
    for(const row of data.rows){
      const label=labels[row.id[0]]||'Запись';
      const info=add(refs,'div');
      add(info,'span',label);
      button(info,row.title,'',()=>read(row,label),'fx-link');
      if(row.symbol)add(info,'span',row.symbol);
      if(row.state!=='ok')add(info,'span',row.state==='stale'?'Возможно, устарело':'Актуальность неизвестна','fx-tag');
    }
  }

  async function read(row,label){
    const box=add(document.body,'dialog','','explorer fx-replay');
    box.setAttribute('aria-label','Запись памяти');
    const top=add(box,'div','','fx-top');
    add(top,'strong','ZeroAIMemory · '+label);
    button(top,'×','Закрыть запись (Esc)',()=>box.close(),'fx-close');
    const stage=add(box,'div','','fx-stage');
    stage.tabIndex=0;
    const controller=new AbortController();
    const {signal}=controller;
    dialog.addEventListener('close',()=>box.close(),{signal});
    box.onclose=()=>{controller.abort();box.remove()};
    box.showModal();
    add(stage,'h2',row.title);
    const status=message(stage,'Читаю запись…');
    let data;
    try{data=await fetchData('references',path,signal,row.id)}catch{}
    if(!box.open)return;
    if(data?.text===undefined){
      status.textContent=data?.message||'Нет доступа к записи. Обновите просмотр.';
      return;
    }
    status.textContent=row.id+' · ревизия '+data.rev+(data.truncated?' · показано начало':'');
    const text=add(stage,'div');
    try{
      const markdown=await loadModule('markdown');
      if(box.open)markdown(text,request,data.text,loadModule);
    }catch{add(text,'pre',data.text)}
  }
};
