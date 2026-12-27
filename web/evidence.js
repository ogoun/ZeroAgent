// Read only the chosen task. Keep review conclusions separate from model-authored steps.
window.evidence=async(id,request,run)=>{
  if(document.querySelector('dialog.evidence'))return;
  if(!document.getElementById('evidence-style')){
    const css=document.createElement('link');
    css.id='evidence-style';css.rel='stylesheet';css.href='./evidence.css';
    document.head.append(css);
  }
  function el(root,tag,text=''){
    const node=document.createElement(tag);node.textContent=text;root.append(node);return node;
  }
  const ctrl=new AbortController();
  const d=el(document.body,'dialog');
  d.className='palette evidence';d.setAttribute('aria-label','План и проверки');
  let url,attempt=0;
  const release=()=>{d.querySelector('video')?.pause();if(url)URL.revokeObjectURL(url);url=null};
  d.onclose=()=>{ctrl.abort();release();d.remove()};
  const top=el(d,'header');
  el(top,'h2','План и проверки');
  const close=el(top,'button','×');
  close.setAttribute('aria-label','Закрыть проверки');
  close.onclick=()=>d.close();
  el(d,'small',run?'Выбранная задача':'Последняя задача проекта');
  const body=el(d,'section','Читаем журнал…');
  body.setAttribute('aria-live','polite');body.tabIndex=0;
  d.showModal();
  try{
    const x=await request({id,evidence:true,run},ctrl.signal,'settings');
    if(!d.open)return;
    if(!x){body.textContent='Пока нет задач в журнале этого проекта.';return}
    body.replaceChildren();
    const lines=s=>s.trim().split('\n').filter(Boolean);
    if(x.reason)el(body,'strong',x.reason);
    const review=lines(x.review);
    const verdict=review.find(t=>t.startsWith('Независимая проверка · '));
    const targets={};
    if(x.claim){
      const {plan,command,receipt,answer,done,files}=x.claim;
      const summary=el(body,'div');
      summary.className='claim';
      el(summary,'b','Критерии /goal выполнены');
      el(summary,'small','Ответ #'+answer+' · завершение #'+done);
      for(const [name,id] of [['План',plan],['Команда',command]]){
        const b=el(summary,'button',name+' #'+id);
        b.disabled=true;
        targets[id]=b;
      }
      el(summary,'small','Код 0 · квитанция #'+receipt+(files?' · файлов '+files:''));
    }
    el(body,x.claim&&!verdict?'small':'strong',verdict||'Нет независимого заключения');
    if(x.media?.length){
      const box=el(body,'details');
      el(box,'summary','Результаты команды');
      box.open=true;
      const nav=el(box,'div');
      const stage=el(box,'div');
      for(const row of x.media){
        const label=(row.video?'Видео':'Изображение')+' №'+row.ordinal;
        const b=el(nav,'button',label);
        b.onclick=async()=>{
          const current=++attempt;
          release();
          stage.textContent='Сверяем файл…';
          for(const other of nav.children)other.setAttribute('aria-pressed',String(other===b));
          try{
            const data=await request({id,action:'proof',reference:row.reference},ctrl.signal,'workspace');
            if(!d.open||current!==attempt)return;
            if(!(data instanceof Blob))throw Error();
            stage.replaceChildren();
            const m=el(stage,row.video?'video':'img');
            if(row.video){m.controls=true;m.preload='metadata';m.playsInline=true}
            else m.alt=label;
            m.onerror=()=>{if(current===attempt)stage.textContent='Формат недоступен.'};
            url=URL.createObjectURL(data);m.src=url;
            el(stage,'small','Содержимое совпало с записью команды.');
          }catch{
            if(current===attempt)stage.textContent='Файл изменился или недоступен. Проверьте доверие к проекту.';
          }
        };
      }
    }
    function show(title,items,ref){
      if(!items.length)return;
      const panel=el(body,'details');
      el(panel,'summary',title);
      panel.open=true;
      for(const row of items){
        const parts=row.split(/((?:BLAKE3|SHA-256) [a-f0-9]{64})/g);
        const item=el(panel,'p');
        const seq=ref?.(row);
        const jump=targets[seq];
        if(jump){
          jump.disabled=false;
          item.tabIndex=-1;
          jump.onclick=()=>{
            panel.open=true;
            item.focus({preventScroll:true});
            item.scrollIntoView({block:'center'});
          };
          delete targets[seq];
        }
        for(const [i,t] of parts.entries()){
          if(i%2){
            const detail=el(item,'details');
            el(detail,'summary','Контрольная сумма');
            el(detail,'code',t);
          }else if(t.trim())el(item,'span',t.trim());
        }
      }
    }
    show('Снимок и согласования',review.filter(t=>t!==verdict));
    show('План агента',lines(x.plan),row=>row.match(/^(?:План · версия|Plan · version) #([0-9]+) · /)?.[1]);
    show('Команды и изменения',lines(x.activity),row=>row.match(/^#([0-9]+) · код 0 · /)?.[1]);
    el(body,'small','Последние 100 вызовов и 50 изменений. Шаги отмечает агент. Код 0 означает успех команды.');
  }catch{body.textContent='Не удалось прочитать журнал.'}
};
