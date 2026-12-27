window.progressView=async(id,request,run)=>{
  if(document.querySelector('dialog.progress-view'))return;
  function el(root,tag,text=''){
    const node=document.createElement(tag);node.textContent=text;root.append(node);return node;
  }
  if(!document.getElementById('progress-style')){
    const css=el(document.head,'link');
    css.id='progress-style';css.rel='stylesheet';css.href='./progressView.css';
  }
  const ctrl=new AbortController();
  const d=el(document.body,'dialog');
  d.className='palette progress-view';d.setAttribute('aria-label','Ход работы');
  d.onclose=()=>{ctrl.abort();d.remove()};
  const top=el(d,'header');
  el(top,'h2','Ход работы');
  const close=el(top,'button','×');
  close.setAttribute('aria-label','Закрыть ход работы');
  close.onclick=()=>d.close();
  el(d,'small',run?'Выбранная задача':'Последняя задача проекта');
  const body=el(d,'section','Читаем журнал…');
  body.setAttribute('aria-live','polite');body.tabIndex=0;
  d.showModal();
  const statuses={queued:'В очереди',running:'Работает',pausing:'Переход к паузе',paused:'Пауза',
    cancelling:'Отмена',blocked_on_budget:'Лимит расходов',done:'Готово',partial:'Частично',
    blocked:'Заблокировано',failed:'Ошибка',cancelled:'Отменено'};
  function usage(c){
    const u=c.usage;
    let s='Запросов '+c.requests+' · инструментов '+c.tools_started;
    if(u.metered)s+=' · вход '+u.input+' · выход '+u.output;
    if(u.gpu_ms)s+=' · GPU '+u.gpu_ms+' мс';
    if(u.calls>c.unpriced_calls)s+=(c.unpriced_calls||u.calls<c.requests?' · известная часть ':' · ')+u.cost_usd.toLocaleString('ru-RU',{maximumFractionDigits:6})+' USD';
    return s;
  }
  try{
    const x=await request({id,progress:true,run},ctrl.signal,'settings');
    if(!d.open)return;
    if(!x){body.textContent='Пока нет задач в журнале этого проекта.';return}
    body.replaceChildren();
    if(x.agents.length>1)el(body,'p','Всего · '+usage(x.totals));
    const parents=new Map();
    for(const [i,a] of x.agents.entries()){
      const {plan:p,context:c,team,forecast,review,work,queue:q}=a;
      const item=el(parents.get(a.parent)||body,'article');
      parents.set(a.id,item);
      const role=a.role==='orchestrator'?'Координатор':i?'Исполнитель':'Основной агент';
      el(item,'strong',role+(i?' '+i:'')+' · '+statuses[a.status]);
      const line=t=>el(item,'p',t);
      if(p?.total)line('Шагов выполнено '+p.completed+' из '+p.total);
      const f=team||forecast;
      if(f){
        line('Прогноз запросов '+(team?'команды ':'исполнителей ')+f.expected_requests+' · факт '+f.observed_requests+
          (f.delta==null?' · в работе':f.delta?' ('+(f.delta>0?'+':'')+f.delta+')':''));
        line('Выбрано '+f.selected+(team?'':' · рекомендация '+f.recommended+(f.manual?' · вручную':' · автоматически')));
      }
      if(work){
        if(work.completed!=null)line('Завершено поручений '+work.completed);
        if(work.file_conflict)line('Пересечение файлов');
        if(work.version_conflict)line('Конфликт версий');
        if(work.missing_read)line('Нет подтверждения чтения');
        if(work.interrupted)line('Работа прервана');
        for(const file of work.files||[]){
          const label={accepted:file.changed?'изменён, итоговая версия прочитана':'без изменений, итоговая версия прочитана',
            missing_read:'нет чтения итоговой версии',unconfirmed:'нет подтверждения в журнале',
            conflict:'сверка версии не пройдена',interrupted:'работа прервана',pending:'ожидается результат',
            not_started:'не начат'}[file.status]||'нет данных';
          line('Файл №'+file.number+' · '+label+(file.read_receipt?' · чтение #'+file.read_receipt:''));
        }
      }
      if(review?.evidence){
        const e=review.evidence;
        line('Отчётов '+e.reports+' · подтверждено ссылок '+e.matched+' из '+e.cited);
      }
      if(q)line('Очередь · черновиков '+q.draft+' · готово к запуску '+q.ready+' · в работе '+q.running+' · просрочено '+q.expired+' · выполнено '+q.done);
      if(a.pending)line('Сообщений без подтверждения '+a.pending);
      if(c?.window)line('Контекст ≈ '+c.estimate+' из '+c.window);
      el(item,'small',usage(a.counters));
    }
    if(x.more)el(body,'small','Показаны первые 100 агентов. Общий расход учитывает всех.');
  }catch{body.textContent='Не удалось прочитать журнал. Откройте окно заново.'}
};
