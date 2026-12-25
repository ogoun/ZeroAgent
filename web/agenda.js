// Browsing never sends a chat message. Running a due job uses the normal permission prompt.
window.agenda=async(id,request,command,act)=>{
  if(document.querySelector('dialog[open]'))return;
  function el(root,tag,text=''){
    const n=document.createElement(tag);n.textContent=text;root.append(n);return n;
  }
  for(const href of ['/settings.css','/agenda.css']){
    if(!document.querySelector('link[href="'+href+'"]')){
      const css=el(document.head,'link');css.rel='stylesheet';css.href=href;
    }
  }
  const d=el(document.body,'dialog');
  d.className='palette prefs agenda';d.setAttribute('aria-label','Расписание');
  const top=el(d,'header');
  el(top,'h2','Расписание');
  const reload=el(top,'button','Обновить');
  const close=el(top,'button','×');
  close.setAttribute('aria-label','Закрыть расписание');close.onclick=()=>d.close();
  const tabs=el(d,'nav');tabs.className='prefs-actions';
  const reset=el(d,'button','Все задания');
  const form=el(d,'form');
  function input(name,example){
    const n=el(el(form,'label',name),'input');n.placeholder=example;return n;
  }
  const rule=input('Правило','every 3600 или 0 9 * * 1-5');
  rule.maxLength=256;rule.required=true;
  const zone=input('Часовой пояс','UTC');zone.maxLength=128;
  el(form,'button','Рассчитать даты').className='primary';
  const label=el(d,'small');label.setAttribute('role','status');
  const list=el(d,'section');
  let view=command.split(' ')[1]||'jobs', data, controller, selected;
  const buttons={};
  for(const [key,name] of Object.entries({jobs:'Задания',calendar:'Календарь',history:'Журнал запусков',preview:'Проверить даты'})){
    const b=buttons[key]=el(tabs,'button',name);
    b.onclick=()=>{view=key;openView()};
  }
  function time(box,date,caption){
    if(caption)box.append(caption+' ');
    const stamp=el(box,'time',date.replace('T',' ').replace('+00:00[UTC]',' UTC').replace(/Z$/,' UTC').replace('[',' · ').replace(']',''));
    stamp.dateTime=date.split('[')[0];
  }
  function draw(){
    for(const [key,b] of Object.entries(buttons)){
      b.className=key===view?'primary':'';
      b.setAttribute('aria-pressed',String(key===view));
    }
    list.replaceChildren();list.scrollTop=0;
    const history=view==='history', calendar=view==='calendar', preview=view==='preview';
    form.hidden=!preview;reload.hidden=preview;reset.hidden=preview||!selected;
    if(preview){
      label.textContent='Проверка без сохранения. Для разового запуска введите at и дату ISO с часовым поясом.';
      return;
    }
    if(!data)return;
    const rows=calendar?data.slots:data[view];
    label.textContent=(selected?'Задание #'+selected+' · ':'')+(history?'Последние 100 записей. Время в UTC.':calendar?
      (data.truncated?'Первые 100 сроков. ':'')+'До пяти сроков на задание, без проверки прав и бюджета.':
      data.more?'Первые 100 заданий. Весь список доступен по /schedule.':'В этой папке · '+rows.length);
    if(!rows)return void el(list,'p','Не удалось рассчитать даты. Введите /schedule calendar для полной проверки.');
    for(const r of rows){
      if(selected&&r.id!==selected)continue;
      const box=el(list,'article');
      const b=el(box,'button','Задание #'+r.id);
      b.title='Выбрать задание во всех вкладках';
      b.onclick=()=>{selected=r.id;draw();reset.focus()};
      el(box,'strong',' · '+(r.state??r.status));
      const info=el(box,'p');
      if(calendar)time(info,r.date);
      else if(history){
        time(info,r.at);
        if(r.at!==r.scheduled){el(info,'br');time(info,r.scheduled,'По плану')}
        if(r.tokens!=null)info.append(' · '+r.tokens+' токенов');
        if(r.reason){el(info,'br');info.append(r.reason)}
      }else{
        info.append(r.rule);
        if(r.next){el(info,'br');time(info,r.next,r.ready?'Срок наступил':'Следующий запуск')}
        if(r.runs!=null){
          el(info,'br');
          info.append('Лимит за сутки · запусков '+r.runs+' · токенов '+r.tokens+(r.web?' · доступ к вебу':''));
        }
        if(r.ready&&act){
          const run=el(box,'button','Запустить задание #'+r.id);
          run.onclick=async()=>{
            run.disabled=true;
            try{await act(id,'reply','/schedule due '+r.id);d.close()}
            catch{label.textContent='Не удалось запросить запуск. Обновите список.'}
          };
        }
      }
    }
    if(!list.childElementCount)el(list,'p',selected?'Нет записей в выборке.':history?'Запусков пока нет.':calendar?'Нет ближайших сроков у активных заданий.':'Нет заданий по расписанию.');
  }
  async function load(preview){
    controller?.abort();
    const {signal}=controller=new AbortController();
    draw();label.textContent='Загрузка…';
    try{
      const result=await request({id,schedule:true,preview},signal,'settings');
      if(signal.aborted||!d.open)return;
      if(preview){
        label.textContent=result.error||'Задание не сохранено.';
        for(const row of result.dates||[])time(list,row.date);
      }else{data=result;draw()}
    }catch{if(!signal.aborted)label.textContent='Расписание недоступно. Повторите попытку.'}
  }
  function openView(){
    controller?.abort();
    if(view==='preview'){draw();rule.focus()}
    else if(data)draw();
    else return load();
  }
  form.oninput=()=>{controller?.abort();draw()};
  form.onsubmit=e=>{e.preventDefault();load([rule.value.trim(),zone.value.trim()])};
  d.onclose=()=>{controller?.abort();d.remove()};
  reset.onclick=()=>{selected=null;draw();buttons[view].focus()};
  reload.onclick=()=>{data=null;load()};
  d.showModal();buttons[view].focus();await openView();
};
