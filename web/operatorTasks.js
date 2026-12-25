window.operatorServiceState=s=>({running:'Запущена',stopped:'Остановлена',paused:'Приостановлена',missing:'Отсутствует',failed:'Ошибка',transitioning:'Меняет состояние'})[s];
window.operatorErrors={denied:'Нет разрешения на узле',failed:'Ошибка выполнения',unsupported:'Система не поддерживается',interrupted:'Выполнение прервано. Проверьте узел перед повтором',expired:'Срок истёк. Результат неизвестен'};
window.operatorTasks=(ui,name,binding,{read_only,schedules,active,history,added,removed,details,reboot})=>{
  const {body,alert,controls,button,call,confirmation,el,ask}=ui;
  body.replaceChildren();
  alert.textContent='';
  const title={listeners:'Слушающие TCP-порты',security_updates:'Обновления безопасности'};
  const recipes=Object.entries(details.inventory.recipes);
  const labelOf=k=>window.operatorJobName(k,title,recipes);
  const frequency={once:'Один раз',daily:'Раз в сутки',weekly:'Раз в неделю'};
  const date=at=>new Date(at*1000).toLocaleString('ru-RU');
  const bar=controls(body);
  button(bar,'← Узлы',()=>call());
  el(bar,'strong',name);
  if(!read_only)button(bar,'В чат',()=>ask(name),true);
  button(bar,'Обновить',()=>call({action:'tasks',name,binding}));
  if(active)el(body,'p','Выдано задание №'+active.id+' · '+labelOf(active.kind)+'. Отмена расписания остановит только будущие запуски.');
  for(const {kind,frequency:period,due} of schedules){
    const row=controls(body);
    el(row,'span',labelOf(kind)+' · '+frequency[period]+' · '+date(due));
    if(!read_only)button(row,period==='once'?'Отменить задание':'Отменить расписание',()=>confirmation(row,labelOf(kind)+'?',{action:'cancel',name,binding,kind}));
  }
  if(!active&&!schedules.length&&!history.length)el(body,'p','Заданий пока нет. Опишите задачу в чате.');
  const free=k=>details.inventory[k]&&active?.kind!==k&&!schedules.some(s=>s.kind===k);
  // Direct controls are optional. Never create a job from a previous result.
  if(!read_only&&(Object.keys(title).some(free) || (details.inventory.packages && details.inventory.security_updates))){
    const more=el(body,'details','','node-actions');
    el(more,'summary','Действия без модели');
    for(const kind of Object.keys(title).filter(free)){
      const row=controls(more),period=el(row,'select'),ports=kind==='listeners';
      period.setAttribute('aria-label','Период · '+title[kind]);
      for(const [key,value] of Object.entries(frequency))el(period,'option',value).value=key;
      const action=ports?'Проверить порты':'Установить обновления безопасности';
      button(row,action,()=>{
        const value=period.value,op={action:'schedule',name,binding,kind,frequency:value};
        if(ports&&value==='once')return call(op);
        confirmation(row,name+' · '+action+' · '+frequency[value]+'?',op);
      });
    }
    window.operatorUpgrade(ui,more,name,binding,details.inventory,active,schedules);
    if(!more.querySelector('button'))more.remove();
  }
  if(!history.length)return;
  const changes=added.length||removed.length;
  if(changes){
    const warning=el(body,'p','Изменения TCP. '+(added.length?'Добавлены '+added.join(', ')+'. ':'')+(removed.length?'Исчезли '+removed.join(', '):''));
    warning.setAttribute('role','alert');warning.style.color='var(--warning)';
  }
  el(body,'strong','Последние результаты');
  for(const row of history.reverse()){
    const {job,at,report}=row;
    el(body,'p','№'+job.id+' · '+labelOf(job.kind)+' · '+date(at));
    const update=report.updated;
    if(report.service_paths)window.operatorPaths(report.service_paths,line=>el(body,'p',line));
    else if(report.service)el(body,'strong',window.operatorServiceState(report.service));
    else if(report.packages)el(body,'strong','Доступно обновлений · '+report.packages.available);
    else if(report.exit)el(body,'strong','Код завершения · '+report.exit.code);
    else if(update)el(body,'strong','Установлено '+update.installed+', осталось '+update.remaining+(update.reboot?(job.id===reboot?.id&&reboot.status==='clear'?'. Перезагрузка больше не требуется':'. При установке требовалась перезагрузка'):''));
    else if(report.ports){
      el(body,'strong','TCP · '+(report.ports.tcp.join(', ')||'нет портов'));
    }else el(body,'strong',window.operatorErrors[report]||'Проверьте узел');
  }
};

// Only edit the visible draft. The user reviews it and submits it in chat.
window.operatorAsk=(name,dialog,parent)=>{
  const input=document.querySelector('.composer textarea');
  if(!input)return;
  dialog.close();
  parent?.close();
  const prefix='На узле '+name+' ';
  if(!input.value.startsWith(prefix)){
    input.setRangeText(prefix,0,0,'end');
    input.dispatchEvent(new Event('input',{bubbles:true}));
  }
  input.focus();
  input.setSelectionRange(input.value.length,input.value.length);
};
