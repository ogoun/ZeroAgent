// Read-only until a user selects a fixed action. Saving is confirmed by bfg.
window.fileChecks=async ({body,button,add,message,load,show,act,id,dialog,attach})=>{
  const card=add(body,'div','','fx-card');
  add(card,'h2','Команды проекта');
  const pending=message(card,'Проверяю файлы проекта и журнал…');
  const data=await load('checks');
  if(!data)return;
  pending.remove();
  if(!data.rows.length)return message(card,'В корне проекта не найдены подходящие команды Cargo, npm, pytest, Ruff или Go.');
  add(card,'p',attach?'«В задачу» добавит команду в черновик. Вы сможете проверить его перед отправкой.':'Открытие окна ничего не запускает.');
  const send=async cmd=>{
    try{await act(id,'reply',cmd);dialog.close()}
    catch{message(card,'Откройте команды заново. Состояние изменилось.')}
  };
  const save=data.rows.some(r=>r.seq);
  if(save && (!act || !data.editable))add(card,'p','Сохранить результат можно между задачами в режиме с правом записи.','fx-notice');
  else if(save && !data.full){
    add(card,'p','Чтобы сохранить проверенную команду, разрешите запись в ZeroAIMemory.');
    button(card,'Настроить полный доступ','',()=>send('/memory full'),'fx-link');
  }
  for(const item of data.rows){
    const row=add(card,'div','','fx-point');
    const info=add(row,'div','','fx-check');
    add(info,'strong',item.purpose);
    const code=add(info,'code',item.command);
    add(info,'small',item.date?'Успешно · '+item.date:'Нет подтверждённого запуска');
    const actions=add(row,'div');
    button(actions,item.file,'',()=>show({path:item.file}));
    const copy=button(actions,'Копировать','',async()=>{
      try{await navigator.clipboard.writeText(item.command);copy.textContent='Скопировано'}
      catch{getSelection()?.selectAllChildren(code);copy.textContent='Нажмите Ctrl+C'}
    });
    if(attach)button(actions,'В задачу','',()=>{
      dialog.close();
      attach('Выполни в корне проекта команду `'+item.command+'` и сообщи результат.');
    });
    if(data.full && data.editable && act && /^\d+$/.test(item.seq))
      button(actions,'Сохранить в память','',()=>send('/checks save '+item.seq));
  }
  add(card,'p','Учитываются последние 100 вызовов инструментов bfg. Для записи нужна квитанция успешного запуска при тех же настройках проекта.');
};
