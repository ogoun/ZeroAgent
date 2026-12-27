// Bound to the current prompt. A card names its run, menu buttons use the latest tree.
window.taskDetails=async(id,request,view,act,loadModule)=>{
  if(document.querySelector('dialog[open]'))return;
  const report={'/inspect':'contextView','/evidence':'evidence','/progress':'progressView'}[view];
  if(report)return (await loadModule(report))(id,request);
  if(!document.getElementById('details-style')){
    const css=document.createElement('link');
    css.id='details-style';css.rel='stylesheet';css.href='./taskDetails.css';
    document.head.append(css);
  }
  function el(parent,tag,text='',cls=''){
    const node=document.createElement(tag);
    node.textContent=text;node.className=cls;parent.append(node);
    return node;
  }
  const controller=new AbortController();
  const d=el(document.body,'dialog','','palette task');
  d.onclose=()=>{controller.abort();d.remove()};
  d.setAttribute('aria-label','Детали задачи');
  const top=el(d,'header');
  el(top,'h2','Детали задачи');
  const close=el(top,'button','×');
  close.setAttribute('aria-label','Закрыть детали задачи');
  close.onclick=()=>d.close();
  const title=el(d,'p',view.run?'Выбранный ответ':'Последняя задача проекта');
  const nav=el(d,'nav');
  nav.setAttribute('aria-label','Разделы задачи');
  const body=el(d,'section');
  body.setAttribute('aria-live','polite');
  const headings=['Расход','Время','Память','Сеть'];
  let data, index=view==='/network'?3:view==='/stats'?1:view==='/cost memory'?2:0;
  headings.forEach((name,i)=>el(nav,'button',name).onclick=()=>{index=i;show()});
  const fmt=n=>n.toLocaleString('ru-RU',{maximumFractionDigits:6});
  function line(label,detail){
    const row=el(body,'article');
    el(row,'strong',label);
    el(row,'p',detail);
  }
  function price(c){
    if(c.known_usd==null)return 'Стоимость неизвестна';
    const value=c.known_usd>0&&c.known_usd<0.000001?'< 0,000001':fmt(c.known_usd);
    return (c.unpriced||c.metered<c.requests?'Известная часть · ':'Стоимость · ')+value+' USD';
  }
  function usage(c){
    const calls='Запросов · '+c.requests+' · учтено '+c.metered;
    if(!c.metered)return calls;
    return calls+' · вход '+fmt(c.input)+' · из кеша '+fmt(c.cached)+' · новый ввод '+fmt(c.fresh)+' · выход '+fmt(c.output);
  }
  function link(label,name){
    const b=el(body,'button',label,'primary');
    b.onclick=async()=>{
      b.disabled=true;
      try{
        const open=await loadModule(name);
        if(d.open&&b.isConnected)await open(id,request,name==='memory'?{run:data.root,parent:b}:data.root,act,loadModule);
      }catch{if(b.isConnected)el(body,'p','Не удалось открыть окно.')}
      finally{b.disabled=false}
    };
  }
  function show(){
    [...nav.children].forEach((b,i)=>{
      b.setAttribute('aria-pressed',String(i===index));
      b.className=i===index?'primary':'';
    });
    body.replaceChildren();
    body.scrollTop=0;
    if(data===undefined)return el(body,'p','Читаем журнал…');
    if(!data)return el(body,'p','Пока нет задач в журнале этого проекта.');
    const {totals,model_time:t,recall:r,network,more,agents}=data;
    if(index===0){
      line(price(totals),usage(totals));
      link('Ход работы','progressView');
      link('Состав контекста','contextView');
      link('План и проверки','evidence');
      if(!totals.metered)el(body,'small','Нет подтверждённых данных о токенах.');
      if(agents.length>1)agents.forEach((a,i)=>line(i?'Исполнитель '+i:'Основной агент',price(a.cost)+' · '+usage(a.cost)));
    }else if(index===1){
      line('Время модели','Измерено '+t.measured+' из '+t.calls+(t.measured?' · сумма '+fmt(t.elapsed_ms)+' мс':''));
      line('До первого токена',t.first_tokens?'В среднем '+Math.round(t.ttft_ms/t.first_tokens)+' мс · замеров '+t.first_tokens:'Нет замеров');
      if(t.compact_calls)line('Сжатие контекста',t.compact_calls+' · '+fmt(t.compact_ms)+' мс входят в сумму');
      el(body,'small','Время вызовов складывается, в том числе у параллельных исполнителей.');
    }else if(index===2){
      line('Подсказки памяти','Автоматических запросов · '+r.requests+' · ошибок '+r.errors);
      if(r.measured)line('Измерено '+r.measured+' из '+r.requests,'Оценка · '+fmt(r.estimated_tokens)+' токенов · '+fmt(r.elapsed_ms)+' мс');
      el(body,'p','Оценка подсказок учитывается отдельно. В истории видны подключение, чтение и запись.');
      link('История памяти','memory');
    }else{
      el(body,'p','Обращения веб-инструментов. Показаны только хосты, без поисковых фраз и адресов страниц.');
      if(!network.length)el(body,'strong','Веб-запросов нет');
      if(more)el(body,'p','Последние 100 обращений');
      for(const row of network){
        const outcome={ok:'Ответ',blocked:'Запрещено',error:'Ошибка'}[row.outcome]||'Исход неизвестен';
        const tool={search:'Поиск',fetch:'Страница'}[row.tool]||'Веб';
        line(row.host||'Хост скрыт',['#'+row.seq,tool,outcome,row.status&&'HTTP '+row.status,
          row.bytes!=null&&fmt(row.bytes)+' Б',row.ms!=null&&fmt(row.ms)+' мс'].filter(Boolean).join(' · '));
      }
    }
  }
  show();d.showModal();
  try{
    data=await request({id,details:true,run:view.run},controller.signal,'settings');
    if(!d.open)return;
    if(data)title.textContent+=' · '+data.root.slice(-8)+' · с учётом исполнителей';
    show();
  }catch{
    if(!d.open)return;
    body.textContent='Не удалось прочитать журнал. Закройте окно и откройте его заново.';
    nav.hidden=true;
  }
};
