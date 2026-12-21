// Read-only until an explicit transition to the regular manual editor.
window.fileCompare=async({dialog,add,button,id,fetchData,request,message,loadModule,show,related,stale,body:workspace},snapshot,path,git=false)=>{
  const box=add(document.body,'dialog','','explorer fx-replay');
  const title=git?'Сравнение с Git':'Сравнение со снимком';
  box.setAttribute('aria-label',title);
  const top=add(box,'div','','fx-top');
  add(top,'strong',title);
  const caption=git&&git(box,top);
  button(top,'×','Закрыть сравнение (Esc)',()=>box.close(),'fx-close');
  const head=add(box,'div','','fx-head');
  const meta=add(head,'div');
  add(meta,'h2',path);
  if(caption){
    const text=add(meta,'p',caption);
    text.className='fx-caption';
  }
  const note=add(meta,'p','Загружаю обе версии…');
  note.setAttribute('role','status');
  const body=add(box,'div','','fx-stage');
  body.tabIndex=0;
  const controller=new AbortController();
  const {signal}=controller;
  dialog.addEventListener('close',()=>box.close(),{signal});
  box.onclose=()=>{controller.abort();box.remove()};
  box.showModal();
  let data;
  try{data=await fetchData(git?'git_compare':'compare',path,signal,snapshot)}catch{}
  if(!box.open)return;
  if(!data?.parts){
    note.textContent=data?.untrusted?'Доступ к проекту закрыт':'Нет доступной пары версий. Нужен существующий текстовый файл до 64 КиБ и его копия без секретов.';
    return;
  }
  const changes=new Map();
  let line=1;
  const context=[];
  for(const [i,[now,then]] of data.parts.entries()){
    if(now!==then){
      const label=add(body,git?'p':'label','',git?'':'fx-pick');
      const pick=git?null:add(label,'input');
      if(pick){
        pick.type='checkbox';
        pick.disabled=!data.revision;
        pick.onchange=update;
      }
      changes.set(i,pick);
      add(label,'span','Участок '+changes.size+' · строка '+line);
      const pre=add(body,'pre');
      for(const [value,sign,cls] of [[now,'− ','fx-minus'],[then,'+ ','fx-plus']]){
        if(!value)continue;
        const text=value.endsWith('\n')?value.slice(0,-1):value+' ⟵ без переноса';
        add(pre,'span',sign+text.replaceAll('\n','\n'+sign),cls);
      }
    }else if(now){
      const pre=add(body,'pre','','fx-hunk');
      const lines=now.replace(/\n$/,'').split('\n');
      const first=i===0,last=i===data.parts.length-1;
      const visible=lines.length<6?lines:[...(first?[]:lines.slice(0,2)),'…',...(last?[]:lines.slice(-2))];
      pre.textContent=visible.join('\n');
      if(lines.length>=6)context.push([pre,pre.textContent,lines.join('\n')]);
    }
    line+=now.split('\n').length-1;
  }
  if(!changes.size){
    body.replaceChildren();
    note.textContent='Текст совпадает. BOM и формат перевода строк при сравнении пропускаются.';
    return;
  }
  note.textContent=git?'− '+snapshot.slice(0,9)+'   ·   + Сейчас':'− Сейчас   ·   + В снимке. При сохранении останется формат текущего файла.';
  if(context.length){
    let full=false;
    const expand=button(head,'Весь текст','',()=>{
      full=!full;
      for(const [pre,short,long] of context)pre.textContent=full?long:short;
      expand.textContent=full?'Свернуть':'Весь текст';
    },'fx-link');
  }
  if(git)return;
  if(!data.revision){
    message(body,'Только просмотр. Для записи дождитесь завершения задачи и проверьте режим и права.');
    return;
  }
  const footer=add(box,'div','','fx-head');
  const count=add(footer,'div');
  count.setAttribute('role','status');
  const all=button(footer,'Выбрать всё','',()=>{
    const target=[...changes.values()].some(p=>!p.checked);
    for(const pick of changes.values())pick.checked=target;
    update();
  },'fx-link');
  const edit=button(footer,'В редактор','',async()=>{
    const proposal=data.parts.map(([now,then],i)=>changes.get(i)?.checked?then:now).join('');
    try{
      const open=await loadModule('fileEditor');
      if(!box.open)return;
      open({id,path,data,request,add,button,proposal,refresh:()=>{
        box.close();
        if(dialog.open){
          stale.add(path);
          show('checkpoints',related);
          message(workspace,'Файл сохранён. Создана новая контрольная точка.');
        }
      }});
    }catch{note.textContent='Редактор недоступен'}
  },'primary fx-link');
  function update(){
    const n=[...changes.values()].filter(p=>p.checked).length;
    count.textContent='Выбрано '+n+' из '+changes.size;
    all.textContent=n===changes.size?'Снять выбор':'Выбрать всё';
    edit.disabled=!n;
  }
  update();
}
