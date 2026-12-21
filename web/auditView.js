// The server projects only public action codes. Verification is explicit and applies
// to the same snapshot as the visible page, so clear the result on every navigation.
window.auditView=async(parent,id,request,el)=>{
  if(!parent.open||document.querySelector('.audit-view'))return;
  const controller=new AbortController();
  const d=el(document.body,'dialog','','palette prefs audit-view');
  d.setAttribute('aria-label','Журнал доступа');
  d.onclose=()=>{controller.abort();d.remove()};
  d.onkeydown=e=>e.stopPropagation();
  const top=el(d,'header');
  el(top,'h2','Журнал доступа');
  const close=el(top,'button','×');
  close.setAttribute('aria-label','Закрыть журнал доступа');
  close.onclick=()=>d.close();
  el(d,'p','Решения по проекту без путей, команд и пояснений.');
  const nav=el(d,'footer','','prefs-actions');
  Object.assign(nav.style,{flex:'none',boxShadow:'none',marginBottom:'0',position:'static'});
  const refresh=el(nav,'button','Обновить'),back=el(nav,'button','Новее'),next=el(nav,'button','Раньше');
  const check=el(nav,'button','Проверить целостность');
  const status=el(d,'p');
  status.setAttribute('role','status');
  const count=el(d,'small');
  const list=el(d,'section');
  list.tabIndex=0;
  list.style.overflowY='auto';
  list.style.minHeight='95px';
  const titles={
    'approval.resolved':'Ответ на запрос',
    'trust.granted':'Проекту дано доверие',
    'trust.revoked':'Доверие отозвано',
    'grant.added':'Предоставлен доступ к каталогу',
    'policy.loaded':'Загружены правила',
    'terminal.mode':'Сохранён режим работы',
    'terminal.code_sync':'Синхронизация кода',
    'terminal.context':'Контекст диалога',
    'checkpoint.restored':'Восстановлена контрольная точка',
    'rule_of_two':'Вызов с повышенным риском',
    'secret.revealed':'Раскрыт секрет',
    'peer.access':'Доступ через узел',
    'peer.control':'Удалённое управление',
    'peer.task':'Задача на узле',
    'peer.upload':'Передача на узел',
    'peer.result':'Результат с узла'
  };
  let stack=[undefined],older;
  async function load(cursors,verify=false){
    for(const b of nav.children)b.disabled=true;
    status.style.color='';
    status.textContent=verify?'Проверяем все записи…':'Читаем журнал…';
    list.replaceChildren();count.textContent='';
    d.scrollTop=list.scrollTop=0;
    try{
      const data=await request({id,audit:true,before:cursors.at(-1),verify},controller.signal,'settings');
      if(!d.open)return;
      stack=cursors;older=data?.before;
      const rows=data?.rows||[];
      status.textContent=!rows.length?'Здесь пока нет записей.':data.verified==null?'Целостность не проверялась.':
        data.verified?'Цепочка записей цела.':'Нарушена целостность у записи № '+data.broken_at+'.';
      if(data?.verified===false)status.style.color='var(--warning)';
      if(rows.length)count.textContent='Страница '+stack.length+' · сначала новые';
      for(const row of rows){
        const entry=el(list,'p');
        const title=row.approved==null?titles[row.action]||'Другое событие':row.approved?'Действие разрешено':'Действие отклонено';
        el(entry,'strong',title);
        el(entry,'br');
        const actor={runtime:'Агент',user:'Пользователь'}[row.actor];
        el(entry,'small',['№ '+row.seq,row.ts!=null&&new Date(row.ts).toLocaleString('ru-RU'),actor].filter(Boolean).join(' · '));
      }
      back.hidden=stack.length===1;
      next.hidden=!older;
      check.disabled=!rows.length;
      next.disabled=back.disabled=false;
    }catch{status.textContent='Журнал недоступен. Обновите или откройте настройки заново.'}
    finally{refresh.disabled=false}
  }
  refresh.onclick=()=>load([undefined]);
  back.onclick=()=>load(stack.slice(0,-1));
  next.onclick=()=>load([...stack,older]);
  check.onclick=()=>load(stack,true);
  d.showModal();
  d.style.display='flex';
  d.style.flexDirection='column';
  await load(stack);
};
