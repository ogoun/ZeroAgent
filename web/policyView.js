// Receives only field categories and public names. Read text through the normal file viewer.
window.policyView=async(parent,id,request,el,loadModule)=>{
  if(!parent.open||document.querySelector('.policy-view'))return;
  const controller=new AbortController(), {signal}=controller;
  const d=el(document.body,'dialog','','palette prefs policy-view');
  d.setAttribute('aria-label','Правила и инструкции');
  d.onclose=()=>{controller.abort();d.remove()};
  d.onkeydown=e=>e.stopPropagation();
  const top=el(d,'header');
  el(top,'h2','Правила и инструкции');
  const close=el(top,'button','×');
  close.setAttribute('aria-label','Закрыть правила');
  close.onclick=()=>d.close();
  const status=el(d,'p','Проверяем доверие…');
  status.setAttribute('role','status');
  d.showModal();
  try{
    const data=await request({id,policy:true},signal,'settings');
    if(!d.open)return;
    status.textContent=data.trusted?'Доверие подтверждено для текущего набора файлов.':'Требуется доверие. Видны только общие правила.';
    if(data.trusted && ['AGENTS.md','CLAUDE.md'].includes(data.file)){
      const path=data.file;
      const button=el(el(d,'nav','','prefs-actions'),'button','Открыть '+path);
      const stage=el(d,'article');
      stage.style.overflowWrap='anywhere';
      button.onclick=async()=>{
        if(stage.childNodes.length){
          stage.replaceChildren();button.textContent='Открыть '+path;return;
        }
        button.disabled=true;
        try{
          const reply=await request({id,action:'preview',path},signal,'workspace');
          if(!d.open)return;
          if(typeof reply.text!=='string')throw Error();
          button.textContent='Скрыть '+path;
          if(!reply.text){el(stage,'p','Файл пуст');return}
          if(new TextEncoder().encode(reply.text).length<=256*1024){
            const render=await loadModule('markdown');
            if(d.open)render(el(stage,'div'),request,reply.text,loadModule);
          }else{
            const raw=el(stage,'pre',reply.text);
            raw.style.whiteSpace='pre-wrap';
          }
        }catch{status.textContent='Файл недоступен. Проверьте доверие и откройте правила заново.'}
        finally{button.disabled=false}
      };
    }else if(data.trusted)el(d,'p','Нет доступного файла инструкций.');
    el(d,'p','Запреты действуют во всех режимах. Правило подтверждения может вызвать вопрос даже в auto. Значения путей, команд и доменов скрыты.');
    if(!data.plan_sync)el(d,'p','Синхронизация плана ограничена правилами.');
    if(!data.code_sync)el(d,'p','Синхронизация карты кода ограничена правилами.');
    const list=el(el(d,'div','','prefs-list'),'details');
    list.open=true;
    el(list,'summary','Правила для новых задач · '+data.count);
    for(const [source,action,what] of data.rows){
      const row=el(list,'div');
      el(row,'span',action);
      const field=el(row,'strong',what);
      if(what.includes('_'))field.style.font='13px/1.5 Consolas,monospace';
      el(row,'small',source);
    }
    if(data.count>data.rows.length)el(d,'p','Показаны первые '+data.rows.length+' правил.');
    if(data.ignored)el(d,'p','Пропущено разрешений проекта · '+data.ignored+'. Проект может только ограничивать доступ.');
    el(d,'strong','Доступ к каталогам в общих настройках');
    el(d,'p','Только чтение · '+data.ro+' · чтение и запись · '+data.rw);
    if(data.ignored_grants)el(d,'p','Пропущено прав на каталоги из проекта · '+data.ignored_grants);
    el(d,'p','При каждом действии дополнительно проверяются встроенные ограничения и режим работы.');
  }catch{status.textContent='Не удалось проверить правила. Откройте настройки заново.'}
};
