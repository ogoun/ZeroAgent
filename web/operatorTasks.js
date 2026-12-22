window.operatorTasks=({body,alert,controls,button,call,confirmation,el},name,binding,{schedules,active,history,baseline,added,removed,details})=>{
  body.replaceChildren();
  alert.textContent='';
  const title={listeners:'Слушающие TCP-порты',security_updates:'Обновления безопасности'};
  const recipes=Object.entries(details.inventory.recipes);
  const labelOf=k=>title[k]||recipes.find(([,id])=>id===k.recipe)?.[0]||'Сценарий';
  const frequency={once:'Один раз',daily:'Раз в сутки',weekly:'Раз в неделю'};
  const date=at=>new Date(at*1000).toLocaleString('ru-RU');
  const bar=controls(body);
  button(bar,'← Узлы',()=>call());
  el(bar,'strong',name);
  button(bar,'Обновить',()=>call({action:'tasks',name,binding}));
  if(active)el(body,'p','Выдано задание №'+active.id+' · '+labelOf(active.kind)+'. Отмена расписания остановит только будущие запуски.');
  for(const kind of Object.keys(title)){
    const label=el(body,'strong',title[kind]);
    const ports=kind==='listeners';
    const plan=schedules.find(s=>s.kind===kind);
    el(body,'p',ports?'На самом узле с --allow-listeners.':
      'Нужны --allow-security-updates и права администратора. Без перезагрузки.');
    if(plan){
      el(body,'p',frequency[plan.frequency]+' · '+date(plan.due));
      const row=controls(body);
      button(row,'Отменить расписание',()=>confirmation(row,'Снять «'+title[kind]+'»?',{action:'cancel',name,binding,kind}));
    }else if(active?.kind!==kind){
      const row=controls(body),period=el(row,'select');
      period.setAttribute('aria-label','Период · '+label.textContent);
      for(const [key,value] of Object.entries(frequency))el(period,'option',value).value=key;
      button(row,ports?'Проверять порты':'Устанавливать обновления',()=>{
        const value=period.value;
        confirmation(row,name+' · '+(ports?'Проверить порты':'Установить обновления безопасности')+' при следующем подключении. '+frequency[value]+'?',{action:'schedule',name,binding,kind,frequency:value});
      });
    }
  }
  if(recipes.length)el(body,'p','Локальные сценарии · '+recipes.map(([n])=>n).join(', '));
  for(const s of schedules.filter(s=>s.kind.recipe)){
    const row=controls(body);
    el(row,'span',labelOf(s.kind)+' · '+frequency[s.frequency]);
    button(row,'Отменить расписание',()=>confirmation(row,labelOf(s.kind)+'?',{action:'cancel',name,binding,kind:s.kind}));
  }
  if(!history.length)return;
  const changes=added.length||removed.length;
  if(changes){
    const warning=el(body,'p','Изменения TCP. '+(added.length?'Добавлены '+added.join(', ')+'. ':'')+(removed.length?'Исчезли '+removed.join(', '):''));
    warning.setAttribute('role','alert');warning.style.color='var(--warning)';
  }
  const last=history.findLast(r=>r.job.kind==='listeners');
  el(body,'strong','Последние результаты');
  const errors={denied:'Нет разрешения на узле',failed:'Ошибка выполнения',unsupported:'Система не поддерживается',interrupted:'Выполнение прервано. Проверьте узел перед повтором',expired:'Срок истёк. Результат неизвестен'};
  for(const row of history.reverse()){
    const {job,at,report}=row;
    el(body,'p','№'+job.id+' · '+labelOf(job.kind)+' · '+date(at));
    const update=report.updated;
    if(report.exit)el(body,'strong','Код завершения · '+report.exit.code);
    else if(update)el(body,'strong','Установлено '+update.installed+', осталось '+update.remaining+(update.reboot?'. Требуется перезагрузка':''));
    else if(report.ports){
      el(body,'strong','TCP · '+(report.ports.tcp.join(', ')||'нет портов'));
      if(row===last){
        if(!baseline||changes){
          const nav=controls(body);
          button(nav,'Принять за образец',()=>confirmation(nav,'Сравнивать с результатом №'+job.id+'?',{action:'baseline',name,binding,id:job.id}));
        }else el(body,'p','Совпадает с образцом');
      }
    }else el(body,'strong',errors[report]||'Проверьте узел');
  }
};
