// Read the verified registry on demand. Only the ordinary /utility command
// can create files or execute a tool, after an explicit confirmation.
const css=document.createElement('link');
css.rel='stylesheet';
css.href='./utilities.css';
document.head.append(css);

window.utilities=async(id,request,field,act,loadModule)=>{
  if(document.querySelector('dialog[open]'))return;
  function add(root,tag,text=''){
    const node=document.createElement(tag);node.textContent=text;root.append(node);return node;
  }
  const ctrl=new AbortController();
  const d=add(document.body,'dialog');
  d.className='palette utilities';
  d.ariaLabel='Утилиты проекта';
  d.onclose=()=>{ctrl.abort();d.remove()};
  const top=add(d,'div');
  add(top,'h2','Утилиты проекта');
  const close=add(top,'button','×');
  close.ariaLabel='Закрыть утилиты';close.onclick=()=>d.close();
  const search=add(d,'input');
  search.ariaLabel='Поиск утилит';
  search.placeholder='Название или операция';
  search.autocomplete='off';
  const status=add(d,'p','Проверяем реестр ZeroAIMemory…');
  status.setAttribute('role','status');
  const list=add(d,'section');
  let create,recipe;
  const form=add(d,'form');
  form.hidden=true;
  const back=add(form,'button','← К списку');
  back.type='button';
  const title=add(form,'h3');
  const note=add(form,'p');
  const input=add(add(form,'label','Строки для обработки'),'textarea');
  input.rows=5;input.spellcheck=false;input.maxLength=32768;
  add(form,'p','Каждая строка — отдельный элемент. Команда и результат видны в локальном диалоге. Перед запуском bfg спросит разрешение.');
  const bottom=add(form,'div');
  const counter=add(bottom,'span');
  const run=add(bottom,'button','Запустить');
  run.className='primary';
  let selected,busy=false;
  function command(){
    const rows=input.value?input.value.split('\n'):[];
    const cmd='/utility run '+selected.name+'@'+selected.pin+' '+JSON.stringify(rows);
    const bytes=new TextEncoder().encode(cmd).length;
    const valid=rows.length&&rows.length<=1024&&bytes<=32768;
    counter.textContent=rows.length>1024?'До 1024 строк':bytes>32768?'Команда больше 32 КиБ':'Строк '+rows.length+' из 1024';
    run.disabled=!valid||busy;
    return valid?cmd:null;
  }
  input.oninput=command;
  function choose(row){
    if(selected?.pin!==row.pin)input.value='';
    selected=row;
    if(create)create.hidden=true;
    list.hidden=search.hidden=status.hidden=true;
    form.hidden=false;
    title.textContent=row.name+'@'+row.version;
    note.textContent=row.operations;
    command();input.focus();
  }
  back.onclick=()=>{
    recipe?.remove();
    recipe=null;
    if(create)create.hidden=false;
    form.hidden=true;
    list.hidden=search.hidden=status.hidden=false;
    search.focus();
  };
  form.onsubmit=async e=>{
    e.preventDefault();
    const cmd=command();
    if(!cmd||busy)return;
    busy=back.disabled=input.disabled=run.disabled=true;
    try{await act(id,'reply',cmd);d.close()}
    catch{
      busy=back.disabled=input.disabled=run.disabled=false;
      counter.textContent='Не удалось передать команду. Проверьте соединение.';
    }
  };
  d.onkeydown=e=>{
    if(e.key==='Escape'&&(recipe||!form.hidden)&&!busy&&!e.isComposing){
      e.preventDefault();
      if(!e.repeat)back.click();
    }
  };
  d.showModal();
  search.focus();
  try{
    const data=await request({id,action:'registry'},ctrl.signal,'memory');
    if(!d.open)return;
    if(data.error){status.textContent=data.error;search.hidden=true;return}
    let edit;
    if(act&&data.publish){
      create=add(d,'button','Создать утилиту');
      create.onclick=()=>edit();
      edit=async row=>{
        create.disabled=true;
        try{
          const init=await loadModule('utilityRecipe');
          if(!d.open||recipe||!form.hidden)return;
          recipe=init(d,add,()=>back.click(),async cmd=>{
            busy=true;
            try{await act(id,'reply',cmd);d.close()}finally{busy=false}
          },data.rows,row);
          create.hidden=list.hidden=search.hidden=status.hidden=true;
          recipe.querySelector(row?'.ops button':'input').focus();
        }catch{status.textContent='Не удалось открыть форму.'}
        finally{create.disabled=false}
      };
    }
    async function history(row){
      if(create)create.hidden=true;
      list.hidden=search.hidden=status.hidden=true;
      const view=recipe=add(d,'section');
      const exit=add(view,'button','← К списку');
      exit.onclick=()=>back.click();exit.focus();
      const p=add(view,'p','Проверяем предыдущие версии…');
      try{
        const result=await request({id,action:'registry',history:row.pin},ctrl.signal,'memory');
        if(!result.rows)throw Error();
        p.textContent=result.more?'Последние 100 заменённых версий':'Предыдущие версии';
        for(const entry of result.rows){
          const item=add(view,'article');
          add(item,'strong',entry.name+'@'+entry.version);
          add(item,'small',entry.verified);
          add(item,'p',entry.operations);
        }
      }catch{p.textContent='Не удалось проверить историю. Откройте реестр заново.'}
    }
    search.oninput=()=>{
      const q=search.value.toLowerCase().trim();
      list.replaceChildren();
      for(const row of data.rows){
        if(!row.description.toLowerCase().includes(q))continue;
        const item=add(list,'article');
        add(item,'strong',row.name+'@'+row.version);
        add(item,'small','Проверено '+row.verified);
        add(item,'p',row.description.replace(row.name+'@'+row.version+' · ',''));
        if(act&&data.run)add(item,'button','Ввести строки').onclick=()=>choose(row);
        if(act&&data.publish&&row.steps)add(item,'button','Новая версия').onclick=()=>edit(row);
        if(row.has_previous)add(item,'button','История версий').onclick=()=>history(row);
      }
      status.textContent=list.childElementCount?
        (data.more?'Первые 100 записей. ':'')+'Проверенные утилиты из общей памяти.':
        q?'Совпадений нет':'В общей памяти пока нет проверенных утилит.';
      if(!data.run)status.textContent+=' Запуск доступен в режиме с правом записи.';
      else if(!data.publish)status.textContent+=' Для публикации нужен полный доступ к памяти.';
      list.scrollTop=0;
    };
    search.oninput();
  }catch{status.textContent='Не удалось загрузить список. Откройте реестр заново.'}
};
