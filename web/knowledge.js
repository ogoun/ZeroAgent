// Deliberate user attachment, no automatic transfer to general chat or a project.
window.knowledge=async(id,request,field,act)=>{
  if(document.querySelector('dialog[open]'))return;
  if(!document.getElementById('knowledge-style')){
    const link=document.createElement('link');
    link.id='knowledge-style';link.rel='stylesheet';link.href='./knowledge.css';
    document.head.append(link);
  }
  function el(root,tag,text=''){
    const node=document.createElement(tag);
    node.textContent=text;root.append(node);return node;
  }
  let controller,rows=[],kind;
  const d=el(document.body,'dialog');
  d.className='palette knowledge';d.setAttribute('aria-label','Общие знания');
  d.onclose=()=>{controller?.abort();d.remove()};
  const top=el(d,'header');
  el(top,'h2','Общие знания');
  const close=el(top,'button','×');
  close.setAttribute('aria-label','Закрыть общие знания');
  close.onclick=()=>d.close();
  el(d,'p','Выбранный текст попадёт в черновик. Проверьте его перед отправкой модели.');
  const tabs=el(d,'div');
  const notes=el(tabs,'button','Записи'), tools=el(tabs,'button','Утилиты');
  const filter=el(d,'input');
  filter.type='search';filter.autocomplete='off';filter.placeholder='Поиск по записям';
  filter.setAttribute('aria-label',filter.placeholder);
  const info=el(d,'p');
  info.setAttribute('role','status');
  const back=el(d,'button','Вернуться к проекту');
  back.hidden=true;
  back.onclick=async()=>{
    back.disabled=true;
    try{await act(id,'reply','/back');d.close()}
    catch(e){info.textContent=e.message;back.disabled=false}
  };
  const list=el(d,'section');
  function show(){
    list.replaceChildren();
    const q=filter.value.toLowerCase().trim();
    for(const row of rows){
      if(!(row.title+' '+row.text).toLowerCase().includes(q))continue;
      const item=el(list,'article');
      el(item,'strong',row.title);
      el(item,'p',row.text);
      el(item,'button','Добавить в вопрос').onclick=()=>{
        if(field.disabled||!field.isConnected)return;
        if(/^\s*[/@]/.test(field.value)){
          info.textContent='Начните с обычного вопроса без команды или адреса проекта.';
          return;
        }
        const text=(field.value?field.value+'\n\n':'')+'Из общих знаний · '+row.title+'\n'+row.text;
        if(text.length>32768){info.textContent='Сократите черновик.';return}
        field.value=text;
        field.dispatchEvent(new Event('input',{bubbles:true}));
        d.close();field.focus();
      };
    }
    if(!list.children.length)el(list,'p',q?'Совпадений нет.':kind==='utilities'?'Проверенных утилит нет.':'Нет доступных записей.');
    list.scrollTop=0;
  }
  async function load(action){
    controller?.abort();
    controller=new AbortController();
    const {signal}=controller;
    kind=action;rows=[];filter.disabled=true;filter.value='';back.hidden=true;
    notes.setAttribute('aria-pressed',String(kind==='knowledge'));
    tools.setAttribute('aria-pressed',String(kind==='utilities'));
    list.replaceChildren();info.textContent='Загружаем…';
    try{
      const data=await request({id,action},signal,'memory');
      if(signal.aborted||!d.open)return;
      if(data.error){info.textContent=data.error;back.hidden=false;return}
      rows=data.rows;
      info.textContent=kind==='utilities'?'Описания проверенных утилит. Без запуска.':'Выдержки из последних 30 активных записей.';
      if(data.more)info.textContent+=' Показана часть списка.';
      filter.disabled=false;
      show();
    }catch{if(!signal.aborted)info.textContent='Не удалось загрузить список. Откройте раздел ещё раз.'}
  }
  notes.onclick=()=>load('knowledge');
  tools.onclick=()=>load('utilities');
  filter.oninput=show;
  d.showModal();await load('knowledge');
};
