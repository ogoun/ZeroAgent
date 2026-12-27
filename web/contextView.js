// Response contains verified sizes and equality flags, never the prompts.
window.contextView=async(id,request,run)=>{
  if(document.querySelector('dialog.context'))return;
  if(!document.getElementById('context-style')){
    const css=document.createElement('link');
    css.id='context-style';css.rel='stylesheet';css.href='./contextView.css';
    document.head.append(css);
  }
  function el(root,tag,text=''){
    const node=document.createElement(tag);
    node.textContent=text;root.append(node);return node;
  }
  const names={tools:'Инструменты',core:'Инструкции',adapter:'Адаптер',overlay:'Дополнения',agents_md:'AGENTS.md',system:'Система',first_message:'Первое сообщение',dialog:'Переписка',control:'Управление'};
  const fmt=n=>n.toLocaleString('ru-RU');
  const ctrl=new AbortController();
  const d=el(document.body,'dialog');
  d.className='palette context';d.setAttribute('aria-label','Состав контекста');
  d.onclose=()=>{ctrl.abort();d.remove()};
  const top=el(d,'header');
  el(top,'h2','Состав контекста');
  const close=el(top,'button','×');
  close.setAttribute('aria-label','Закрыть контекст');
  close.onclick=()=>d.close();
  const title=el(d,'p',run?'Выбранная задача':'Последняя задача');
  const box=el(d,'section','Проверяем запрос…');
  box.setAttribute('aria-live','polite');box.tabIndex=0;
  d.showModal();
  try{
    const x=await request({id,context:true,run},ctrl.signal,'settings');
    if(!d.open)return;
    if(!x){box.textContent='У основного агента пока нет запросов в этой задаче.';return}
    title.textContent+=' · основной агент';
    box.replaceChildren();
    el(box,'strong','Ход '+x.turn+' · '+fmt(x.bytes)+' Б');
    el(box,'p','Размер запроса в журнале, канонический JSON. Вход '+(x.input?fmt(x.input):'≈ '+fmt(x.estimate))+' из '+fmt(x.n_ctx)+' токенов.');
    if(x.input&&x.cached!=null)el(box,'p','Из кеша · '+fmt(x.cached)+' токенов ('+fmt(Math.round(x.cached*1000/x.input)/10)+' %)');
    else el(box,'p','Доля кеша неизвестна');
    const table=el(box,'table');
    function row(tag,values){
      const tr=el(table,'tr');
      for(const value of values)el(tr,tag,value);
      return tr;
    }
    const diff=x.previous!=null;
    row('th',['Блок','Байты','≈ ток.',...diff?['Δ Б']:[]]);
    for(const b of x.blocks){
      const change=b.delta==null?'—':(b.delta>0?'+':'')+fmt(b.delta);
      const tr=row('td',[names[b.name],fmt(b.bytes),fmt(b.tokens),...diff?[change]:[]]);
      if(b.changed)el(tr.firstChild,'small','Изменён');
    }
    el(box,'p','Блоки без обёртки JSON.'+(diff?' Δ Б — разница с ходом '+x.previous+'. Для переписки и управления сравнивается только размер.':''));
    el(box,'strong','Прогноз · '+fmt(x.next_turn)+' токенов');
    const f=x.forecast;
    if(f){
      const total=x.next_turn+f.reserve;
      const meter=el(box,'progress');
      meter.max=f.window;meter.value=total;meter.setAttribute('aria-label','Окно с резервом на ответ');
      el(box,'p','С резервом '+fmt(f.reserve)+' на ответ · '+fmt(total)+' из '+fmt(f.window)+'.');
      el(box,'p','От '+fmt(f.prune)+' токенов агент проверит старые результаты инструментов. Для замены ссылкой подходят '+f.results+' ('+fmt(f.bytes)+' Б).');
      el(box,'p','Если останется от '+fmt(f.compact)+' токенов, ранняя переписка может перейти в сводку.');
    }
  }catch{box.textContent='Не удалось проверить запрос по журналу. Откройте окно заново.'}
};
