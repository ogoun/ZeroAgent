// Read only the inventory shown in Settings. Choosing a skill edits a draft.
window.skills=async(id,request,field,act)=>{
  if(document.querySelector('dialog[open]'))return;
  function el(root,tag,text=''){
    const n=document.createElement(tag);n.textContent=text;root.append(n);return n;
  }
  if(!document.getElementById('skills-style')){
    const css=el(document.head,'link');css.id='skills-style';css.rel='stylesheet';css.href='./skills.css';
  }
  const ctrl=new AbortController();
  const d=el(document.body,'dialog');
  const title='Навыки и MCP';
  d.className='palette skills';d.setAttribute('aria-label',title);
  const top=el(d,'header');
  el(top,'h2',title);
  const close=el(top,'button','×');
  close.setAttribute('aria-label','Закрыть навыки');close.onclick=()=>d.close();
  const filter=el(d,'input');
  filter.maxLength=128;filter.placeholder='Название или источник';filter.setAttribute('aria-label','Поиск навыков и MCP');
  const status=el(d,'p');status.setAttribute('role','status');
  const list=el(d,'section');
  const foot=el(d,'footer');
  const more=el(foot,'button','Ещё');
  const install=el(foot,'button','Установить навык');
  install.hidden=!act;
  more.hidden=true;
  let revision=0,page=0,pending=Promise.resolve(),timer;
  const pick=name=>{
    if(!field.isConnected||field.disabled)return;
    const body=field.value.replace(/^\s*\/skill\s+[a-z0-9-]+(?:\s|$)/,'');
    if(/^\s*[/@]/.test(body)){
      status.textContent='Сохраните текущую команду или освободите черновик.';return;
    }
    const text='/skill '+name+' '+body;
    if(text.length>32768){status.textContent='Сократите черновик.';return}
    field.value=text;
    field.dispatchEvent(new Event('input',{bubbles:true}));
    d.close();field.focus();
  };
  function load(index){
    const rev=++revision;
    more.hidden=true;
    if(!index)list.replaceChildren();
    status.textContent='Читаем список…';
    const current=()=>rev===revision&&d.open;
    // At most one scan per window. If the query changes, skip queued scans.
    pending=pending.then(async()=>{
      if(!current())return;
      try{
        const data=await request({id,page:index,filter:filter.value},ctrl.signal,'settings');
        if(!current())return;
        page=index;
        const first=list.childElementCount;
        for(const [name,source,note,selectable,files,changed,update] of data.items){
          const row=el(list,selectable&&act?'button':'article');
          el(row,'b',name);el(row,'span',source);el(row,'small',note);
          if(selectable&&act)row.onclick=()=>pick(name);
          if(files){
            const diff=el(row,'details');
            el(diff,'summary','Сравнить файлы');
            diff.ontoggle=()=>{if(!diff.open)for(const child of diff.querySelectorAll('details'))child.open=false};
            files.forEach((line,i)=>{
              if(!changed.includes(i)){el(diff,'div',line);return}
              const file=el(diff,'details');
              el(file,'summary',line);
              file.ontoggle=async()=>{
                file.querySelector('pre')?.remove();
                if(!file.open)return;
                const out=el(file,'pre','Сравниваем…');
                try{
                  const data=await request({id,packDiff:[name,i]},ctrl.signal,'settings');
                  out.textContent=data.lines;
                }catch{out.textContent='Сравнение недоступно. Проверьте доверие и содержимое файла.'}
              };
            });
            if(act&&update){
              const b=el(row,'button','Обновить '+name);
              b.onclick=()=>manage(b,' update '+name);
            }
          }
        }
        more.hidden=!data.more;
        status.textContent=list.childElementCount?act?'Выберите навык для черновика. Отправка вручную.':'':'Ничего не найдено';
        if(index)list.children[first]?.scrollIntoView({block:'start'});
        else list.scrollTop=0;
      }catch{if(current())status.textContent='Не удалось обновить список. Откройте окно заново.'}
    });
  }
  d.onclose=()=>{clearTimeout(timer);ctrl.abort();d.remove()};
  filter.oninput=()=>{
    revision++;clearTimeout(timer);list.replaceChildren();more.hidden=true;
    status.textContent='Ищем…';timer=setTimeout(()=>load(0),140);
  };
  d.onkeydown=e=>{
    if(e.isComposing)return;
    const items=[...list.querySelectorAll(':scope>button')];
    if(e.target!==filter&&!items.includes(e.target))return;
    if(e.key==='Enter'&&e.target===filter&&items.length===1&&more.hidden){
      e.preventDefault();items[0].click();
    }
    if(e.key==='ArrowDown'||e.key==='ArrowUp'){
      e.preventDefault();
      const i=items.indexOf(e.target)+(e.key==='ArrowDown'?1:-1);
      (items[i]||filter).focus();
    }
  };
  more.onclick=()=>load(page+1);
  async function manage(button,what){
    button.disabled=true;
    try{await act(id,'reply','/packs'+what);d.close()}
    catch{status.textContent='Не удалось открыть пакет.';button.disabled=false}
  };
  install.onclick=()=>manage(install,'');
  d.showModal();filter.focus();load(0);
};
