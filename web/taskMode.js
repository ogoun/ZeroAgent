// Only the server can commit a mode. Keep the current selection until the
// journal acknowledgement arrives, including after a reconnect.
window.taskMode=(select,live,current,send)=>{
  const modes=[['ask','Спрашивать'],['read-only','Только читать'],['plan','Планировать'],
    ['accept-edits','Разрешать правки'],['auto','Авто · проект'],['unattended','Не спрашивать'],
    ['auto save','Запомнить авто для папки…']];
  for(const [key,label] of modes){
    if(live && ['read-only','plan','auto save'].includes(key))continue;
    const option=new Option(label,key);
    if(key==='unattended')option.title='Локальные команды и файлы, включая доступ за пределами проекта, до конца задачи. Права узлов не меняются.';
    select.add(option);
  }
  if(live)select.title='Режим этой задачи со следующей группы команд. Уже начатые операции продолжатся.';
  select.value=current();
  select.onchange=()=>{
    const next=select.value;
    select.value=current();
    if(live)send(select.value+' '+next,'task_mode');
    else send('/mode '+next);
  };
};
