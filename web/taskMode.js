// Only the server can commit a mode. Keep the current selection until the
// journal acknowledgement arrives, including after a reconnect.
window.taskMode=(select,live,current,send)=>{
  const modes=[['ask','Спрашивать'],['read-only','Только читать'],['plan','Планировать'],
    ['accept-edits','Разрешать правки'],['auto','Авто · проект'],['unattended','Не спрашивать · до конца задачи'],
    ['auto save','Запомнить авто для папки…']];
  for(const [key,label] of modes){
    if(live && ['read-only','plan','auto save'].includes(key))continue;
    const option=new Option(label,key);
    if(key==='unattended')option.title='Локальная работа даже вне проекта и разовые действия на выбранных узлах до конца задачи. Явные правила узлов и групп сохраняются.';
    select.add(option);
  }
  select.title='Для следующей задачи. Режим проекта меняется через «Сохранить режим».';
  if(live)select.title='Режим этой задачи со следующей группы команд. Уже начатые операции продолжатся.';
  const why=document.createElement('button');
  why.type='button';
  why.textContent='?';
  why.title='Какие разрешения действуют';
  why.setAttribute('aria-label',why.title);
  select.after(why);
  why.onclick=()=>{
    const d=document.createElement('dialog');
    d.className='palette';
    const add=(tag,text)=>{
      const el=document.createElement(tag);el.textContent=text;d.append(el);return el;
    };
    d.setAttribute('aria-label',why.title);
    const head=add('h2',live?'Для этой задачи':'Для следующей задачи');
    head.append(' · ',select.selectedOptions[0]?.textContent||'');
    const rules={
      ask:'Правки и команды с подтверждением.',
      'read-only':'Только чтение. Изменения запрещены.',
      plan:'Планирование без правок и команд.',
      'accept-edits':'Правки без подтверждения, команды с подтверждением.',
      auto:'Обычные правки и команды внутри проекта без подтверждения. Для выхода за пределы проекта требуется разрешение.',
      unattended:'Локальная работа даже вне проекта и разовые действия на выбранных узлах до конца задачи. Явные правила узлов и групп сохраняются.'
    };
    add('p',rules[current()]||select.title);
    add('p','Права узлов и групп проверяются отдельно в разделе «Узлы». Этот выбор их не меняет.');
    if(live)add('p',select.title);
    add('h3','По умолчанию в проекте');
    add('p','Вне задачи выберите режим и нажмите «Сохранить режим». «Не спрашивать» действует только до конца одной задачи.');
    const close=add('button','Закрыть');close.onclick=()=>d.close();
    d.onclose=()=>d.remove();
    document.body.append(d);d.showModal();
  };
  select.value=current();
  select.onchange=()=>{
    const next=select.value;
    select.value=current();
    if(live)send(select.value+' '+next,'task_mode');
    else send('/mode '+next);
  };
};
