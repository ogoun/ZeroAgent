// Creation has its own request and never consumes a waiting chat prompt.
window.newProject=async(_,request,choose)=>{
  if(document.querySelector('dialog[open]'))return;
  function add(parent,tag,text=''){
    const node=document.createElement(tag);
    node.textContent=text;parent.append(node);return node;
  }
  const d=add(document.body,'dialog');
  d.className='palette new-project';
  const heading='Новый проект';
  d.setAttribute('aria-label',heading);
  const title=add(d,'header');
  add(title,'h2',heading);
  const close=add(title,'button','×');
  close.setAttribute('aria-label','Закрыть');
  const controller=new AbortController();
  const post=body=>request(body,controller.signal,'rooms');
  let busy=false;
  d.oncancel=e=>{if(busy)e.preventDefault()};
  d.onclose=()=>{controller.abort();d.remove()};
  close.onclick=()=>d.close();
  const form=add(d,'form');
  const status=add(d,'p','Загружаем настройки…');
  status.role='status';
  d.showModal();
  let options;
  try{options=await post({op:'defaults'})}
  catch{status.textContent='Не удалось загрузить параметры проекта.';return}
  if(!d.open)return;
  status.textContent='';
  function field(text,key,value){
    const l=add(form,'label',text);
    const select=Array.isArray(value);
    const el=add(l,select?'select':'input');
    el.name=key;
    if(select)for(const [v,t] of value)el.add(new Option(t,v));
    else if(typeof value==='boolean'){
      el.type='checkbox';el.checked=value;l.prepend(el);
    }else{
      el.required=true;el.value=value;el.autocomplete='off';
    }
    return el;
  }
  const name=field('Название проекта','name','');
  name.maxLength=120;
  const parent=field('Каталог для новых проектов','parent',options.parent);
  const dest=add(form,'output');
  function path(){
    const base=parent.value.trim();
    const leaf=name.value.trim();
    dest.textContent=leaf?base.replace(/[\\/]+$/,'')+(base.includes('\\')?'\\':'/')+leaf:'';
  }
  parent.oninput=name.oninput=path;path();
  const remember=field('Использовать этот каталог по умолчанию','remember',true);
  const model=field('Модель','model',[['','По умолчанию'],...options.models.map(m=>[m.id,m.id+' · '+m.backend])]);
  model.value=options.models.find(m=>m.active)?.id||'';
  const mode=field('Режим работы','mode',[
    ['ask','Спрашивать'],['read-only','Только чтение'],['plan','Планирование'],
    ['accept-edits','Разрешать правки'],['auto','Авто · без обычных подтверждений']
  ]);
  const memory=field('Подключить ZeroAIMemory','memory',false);
  const readme=field('Создать README.md','readme',false);
  const hint=add(form,'small');
  mode.onchange=memory.onchange=()=>{
    hint.textContent=memory.checked||mode.value!=='ask'?'После создания подтвердите доверие к папке. Доступ к памяти подтверждается отдельно.':'';
  };
  const submit=add(form,'button','Создать проект');
  submit.className='primary';
  form.onsubmit=async e=>{
    e.preventDefault();
    if(busy)return;
    const settings={name:name.value.trim(),parent:parent.value.trim(),remember:remember.checked,
      model:model.value||null,mode:mode.value,memory:memory.checked,readme:readme.checked};
    busy=submit.disabled=close.disabled=true;
    status.textContent='Создаём проект…';
    try{
      const data=await post({op:'create',settings});
      d.close();choose(data.room);
    }catch{
      status.textContent='Не удалось создать проект. Проверьте имя, модель, права и наличие свободного места. Родительский каталог должен существовать, а папка проекта должна быть новой.';
    }finally{busy=submit.disabled=close.disabled=false}
  };
  name.focus();
};
