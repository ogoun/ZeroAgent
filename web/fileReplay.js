// Separate modal so Esc returns to the same file, scroll position and history.
window.fileReplay=({dialog,add,button,fetchData,seq})=>{
  const box=add(document.body,'dialog','','explorer fx-replay');
  box.setAttribute('aria-label','Правки запуска');
  const top=add(box,'div','','fx-top');
  add(top,'strong','Правки запуска');
  button(top,'×','Закрыть правки (Esc)',()=>box.close(),'fx-close');
  const head=add(box,'div','','fx-head');
  const title=add(head,'div');
  const name=add(title,'h2');
  const totals=add(title,'p');
  const prev=button(head,'←','Предыдущая правка',()=>show(current.prev));
  const index=add(head,'span');
  const next=button(head,'→','Следующая правка',()=>show(current.next));
  const stage=add(box,'div','','fx-stage');
  stage.tabIndex=0;
  stage.setAttribute('aria-live','polite');
  const session=new AbortController();
  const {signal}=session;
  let current={};
  async function show(id){
    if(!id)return;
    current={};
    // Disabling a focused control would send Esc to the underlying explorer.
    if([prev,next].includes(document.activeElement))box.focus();
    prev.disabled=next.disabled=true;
    name.textContent='Читаю журнал…';
    index.textContent=totals.textContent=stage.textContent='';
    let data;
    try{data=await fetchData('replay',String(id),signal)}catch{}
    if(signal.aborted || !box.open)return;
    if(!data?.name){
      name.textContent=data?.untrusted?'Доступ к проекту закрыт':'Запись недоступна';
      return;
    }
    current=data;
    name.textContent=data.name;
    index.textContent=data.index+' из '+data.count;
    prev.disabled=!data.prev;
    next.disabled=!data.next;
    stage.scrollTop=0;
    if(data.limited)add(stage,'p','Показаны шаги из последних 1 000 изменений проекта.','fx-count');
    const edit=data.detail;
    if(!edit){
      add(stage,'p','Для этой правки нет доступного фрагмента.');
      return;
    }
    totals.textContent=edit.tool+' · +'+edit.added+' −'+edit.removed;
    const pre=add(stage,'pre');
    for(const line of edit.diff.slice(0,-1).split('\n')){
      const cls={'+':'fx-plus','-':'fx-minus','@':'fx-hunk'}[line[0]]||'';
      add(pre,'span',line+'\n',cls);
    }
    if(edit.truncated)add(stage,'p','Показано начало изменений.','fx-count');
  }
  dialog.addEventListener('close',()=>box.close(),{signal});
  box.onkeydown=e=>{
    if(e.altKey || e.ctrlKey || e.metaKey || e.shiftKey)return;
    if(e.key==='Escape'){if(!e.repeat)box.close()}
    else if(e.key==='ArrowLeft')show(current.prev);
    else if(e.key==='ArrowRight')show(current.next);
    else return;
    e.preventDefault();
    e.stopPropagation();
  };
  box.onclose=()=>{session.abort();box.remove()};
  box.showModal();
  show(seq);
};
