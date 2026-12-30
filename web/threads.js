// Switching the event stream affects this tab only. The worker stays on the server.
export function threads(root,request,current,choose,forget,sheet){
  const put=(parent,tag,text='',cls='')=>{
    const el=document.createElement(tag);el.className=cls;el.textContent=text;parent.append(el);return el;
  };
  sheet('threads');
  const toggle=put(root,'button');
  toggle.dataset.guide='threads';
  const arrow=put(toggle,'span','▸');arrow.setAttribute('aria-hidden','true');
  toggle.append('Диалоги');
  const badge=put(toggle,'small');badge.role='status';
  const section=put(root,'section');
  const add=put(section,'button','+ Добавить диалог');
  const list=put(section,'div');
  const error=put(section,'small');error.role='alert';
  section.hidden=true;toggle.setAttribute('aria-expanded','false');
  let alive=true,timer,version='',seq=0,busy=false,popup;
  const post=body=>request({room:current(),...body},undefined,'rooms');
  const title=r=>r.name||'Основной диалог';
  const label={input:'Нужен ответ',approval:'Нужно разрешение',running:'В работе',ready:'Готов к работе',paused:'На паузе',saved:'Сохранён'};
  const waiting=r=>r.state==='input'||r.state==='approval'||!!r.attention;
  function dialog(text){
    sheet('palette');
    const d=popup=put(document.body,'dialog','','palette thread-form');
    d.setAttribute('aria-label',text);
    const head=put(d,'header');
    put(head,'h2',text);
    const close=put(head,'button','×');close.setAttribute('aria-label','Закрыть');close.onclick=()=>d.close();
    d.onclose=()=>{d.remove();if(d===popup)popup=null};
    d.oncancel=e=>{if(busy)e.preventDefault()};
    return d;
  }
  async function action(payload,d){
    if(busy)return;
    const origin=current();
    busy=true;
    const alert=d?.querySelector('[role=alert]')||error;
    alert.textContent='';
    if(d)d.inert=true;
    try{
      const answer=await post(payload);
      if(!alive||origin!==current())return;
      if(payload.op==='delete_thread'){
        forget(payload.key);
        if(payload.key===origin&&answer.room!==origin)choose(answer.room);
      }else choose(answer.room);
      d?.close();version='';refresh();
    }catch{if(alive)alert.textContent='Диалог изменился или недоступен. Проверьте список и повторите попытку.'}
    finally{busy=false;if(d)d.inert=false}
  }
  add.onclick=()=>{
    const d=dialog('Добавить диалог');
    const f=put(d,'form');
    const input=put(put(f,'label','Название диалога'),'input');
    input.maxLength=80;input.required=true;input.autofocus=true;
    put(f,'p','Другая задача продолжит работу. Файлы и память проекта общие для всех диалогов.');
    put(f,'small').role='alert';
    put(f,'button','Создать диалог','primary');
    f.onsubmit=e=>{e.preventDefault();if(input.value.trim())action({op:'add_thread',name:input.value.trim()},d)};
    d.showModal();
  };
  function remove(r){
    const d=dialog('Удалить диалог?');
    put(d,'strong',title(r));
    put(d,'p',r.thread?'Этот диалог исчезнет на всех устройствах.':'Вместо основного диалога откроется пустой. Это изменение увидят все устройства.');
    put(d,'p','Файлы, журнал запусков и память проекта сохранятся.');
    put(d,'small').role='alert';
    const bar=put(d,'div');
    const cancel=put(bar,'button','Отмена');cancel.autofocus=true;cancel.onclick=()=>d.close();
    put(bar,'button','Удалить диалог','remove-thread').onclick=()=>action({op:'delete_thread',key:r.room,cursor:r.cursor},d);
    d.showModal();
  }
  function draw(rows){
    const here=rows.find(r=>!r.thread);
    if(here)root.primary=here.room;
    root.cursors=new Map(rows.map(r=>[r.room,r.cursor]));
    const value=JSON.stringify([current(),rows.map(({cursor,...r})=>r)]);
    if(value===version)return;
    version=value;
    const focus=list.contains(document.activeElement)?document.activeElement.dataset.room:null;
    list.replaceChildren();
    for(const r of rows){
      const row=put(list,'div','','catalog-row');
      const select=put(row,'button',title(r));
      select.dataset.room=r.room;
      if(r.room===current())select.setAttribute('aria-current','page');
      put(select,'small',[label[r.state],r.since&&new Date(r.since).toLocaleString(),r.model].filter(Boolean).join(' · '));
      select.classList.toggle('attention',waiting(r));
      select.onclick=()=>{
        if(r.state==='saved')action({op:'open_thread',key:r.room});
        else choose(r.room);
      };
      const del=put(row,'button','×','unlist');
      del.setAttribute('aria-label','Удалить диалог'+' · '+title(r));
      del.disabled=!['ready','paused','saved'].includes(r.state);
      del.title=del.disabled?'Сначала завершите задачу.':'Удалить диалог';
      del.onclick=()=>remove({...r,cursor:root.cursors.get(r.room)});
      if(focus===r.room)select.focus({preventScroll:true});
    }
  }
  async function refresh(){
    clearTimeout(timer);
    const id=++seq,origin=current();
    if(!alive||section.hidden)return;
    try{
      const data=await post({op:'threads'});
      if(id===seq&&alive&&origin===current()){
        error.textContent='';draw(data.rows);
      }
    }catch{if(alive&&id===seq)error.textContent='Не удалось открыть список диалогов.'}
    finally{if(alive&&id===seq&&!section.hidden)timer=setTimeout(refresh,document.hidden?10000:2000)}
  }
  toggle.onclick=()=>{
    section.hidden=!section.hidden;
    toggle.setAttribute('aria-expanded',String(!section.hidden));
    arrow.textContent=section.hidden?'▸':'▾';
    refresh();
  };
  let path;
  root.update=rows=>{
    const here=rows.find(r=>r.room===current());
    if(!here)return;
    root.primary=rows.find(r=>!r.thread&&r.path===here.path)?.room;
    const count=rows.filter(r=>r.path===here.path&&waiting(r)).length;
    badge.textContent=count?'● '+count:'';
    if(path!==here.path||list.querySelector('[aria-current]')?.dataset.room!==current()){
      path=here.path;
      if(!section.hidden)refresh();
    }
  };
  root.changed=()=>{
    root.primary=null;list.replaceChildren();version='';badge.textContent='';popup?.close();refresh();
  };
  return ()=>{alive=false;clearTimeout(timer);popup?.close();delete root.changed;delete root.update};
}
