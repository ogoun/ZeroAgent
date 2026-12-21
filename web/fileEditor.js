// Separate modal, so Escape and cursor keys never navigate the file list.
window.fileEditor=({id,path,data,request,add,button,refresh,proposal})=>{
  const box=add(document.body,'dialog','','explorer fx-editor');
  box.setAttribute('aria-label','Редактор файла');
  const top=add(box,'div','','fx-head');
  const meta=add(top,'div');
  add(meta,'h2',path);
  const format=data.text.includes('\r\n')?'CRLF':'LF';
  const info=add(meta,'p');
  const save=button(top,'Сохранить','',()=>ask('save'),'primary fx-link');
  save.title='Сохранить · Ctrl+S';
  const cancel=button(top,'Закрыть','',close,'fx-link');
  cancel.title='Закрыть · Esc';
  const text=add(box,'textarea');
  text.setAttribute('aria-label','Текст файла');
  text.spellcheck=false;
  text.autocomplete='off';
  text.autocapitalize='off';
  text.value=data.text.replace(/^\uFEFF/,'');
  const original=text.value;
  if(proposal!==undefined)text.value=proposal;
  const foot=add(box,'div','','fx-head');
  const note=add(foot,'div');
  note.setAttribute('role','status');
  const prompt=add(top,'div');
  prompt.setAttribute('role','status');
  const no=button(top,'Нет (N)','',resume,'fx-link');
  const yes=button(top,'Да (y)','',accept,'primary fx-link');
  let action='',busy=false;
  const dirty=()=>original!==text.value;
  const errors={
    changed:'Файл изменился на диске. Скопируйте свои правки и откройте файл заново.',
    content:'Сохранение недоступно. Проверьте текст и удалите секретные данные.',
    denied:'Запись запрещена. Проверьте доверие к проекту, режим и права на файл.',
    snapshot:'Не удалось сохранить контрольную точку. Проверьте версию файла и место на диске.',
    write:'Запись не подтверждена. Скопируйте правки и проверьте файл на диске.'
  };
  function update(message){
    const value=format==='LF'?text.value:text.value.replaceAll('\n','\r\n');
    const size=new TextEncoder().encode(value).length+(data.text.startsWith('\uFEFF')?3:0);
    const large=size>65536;
    const bytes=size<1024?size+' Б':(size/1024).toFixed(1)+' КиБ';
    info.textContent='UTF-8 · '+format+' · '+bytes+(dirty()?' · Есть правки':'');
    save.disabled=!dirty()||large||!!action||busy;
    cancel.disabled=text.readOnly=!!action||busy;
    save.hidden=cancel.hidden=!!action;
    yes.hidden=no.hidden=!action||busy;
    prompt.hidden=!action;
    prompt.textContent=action?message:'';
    note.textContent=action?'Перед записью проверяется версия файла.':message||(large?'Размер превышает 64 КиБ.':'Ctrl+S — сохранить · Esc — закрыть');
  }
  function resume(message){
    action='';
    update(typeof message==='string'?message:'');
    text.focus();
  }
  function ask(kind){
    if(action||busy)return;
    action=kind;
    update(kind==='save'?'Создать контрольную точку и сохранить файл? [y/N]':'Отменить правки и закрыть файл? [y/N]');
    no.focus();
  }
  function close(){
    if(busy)return;
    if(action)return resume();
    if(dirty())return ask('discard');
    box.close();
  }
  async function accept(){
    if(!action||busy)return;
    if(action==='discard')return box.close();
    busy=true;
    update('Сохраняю…');
    box.focus();
    let result;
    try{result=await request({id,path,revision:data.revision,text:text.value,confirm:true},undefined,'file-edit')}
    catch{result={reason:'write'}}
    busy=false;
    if(!result.saved)return resume(errors[result.reason]||errors.write);
    box.close();
    refresh();
  }
  text.oninput=()=>update();
  box.onkeydown=e=>{
    if(e.isComposing)return;
    if((e.ctrlKey||e.metaKey)&&e.code==='KeyS'){
      e.preventDefault();
      if(!e.repeat&&!save.disabled)ask('save');
    }else if(e.key==='Escape'){
      e.preventDefault();
      if(!e.repeat)close();
    }else if(action&&!busy&&!e.ctrlKey&&!e.metaKey&&!e.altKey&&['KeyY','KeyN'].includes(e.code)){
      e.preventDefault();
      if(!e.repeat)e.code==='KeyY'?accept():resume();
    }
  };
  const warn=e=>{if(dirty()){e.preventDefault();e.returnValue=''}};
  window.addEventListener('beforeunload',warn);
  box.oncancel=e=>{e.preventDefault();close()};
  box.onclose=()=>{window.removeEventListener('beforeunload',warn);box.remove()};
  box.showModal();
  resume();
};
