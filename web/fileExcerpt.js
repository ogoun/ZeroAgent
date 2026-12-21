// Use only the already masked preview. Browser ranges preserve source CRLF
// inside <pre>. For rendered Markdown copy the visible text as the browser does.
window.fileExcerpt=({head,stage,dialog,text,name,line,attach,button,loadModule,signal})=>{
  const pick=button(head,'Вложить…','Выбрать строки для задачи',choose,'fx-link');
  const normal=pick.title;
  let active=false,warning;
  function selection(){
    const s=window.getSelection();
    if(s?.rangeCount!==1 || s.isCollapsed)return '';
    const range=s.getRangeAt(0);
    if(!stage.contains(range.commonAncestorContainer))return '';
    return stage.firstElementChild?.tagName==='PRE'?range.toString():s.toString();
  }
  function refresh(){
    warning?.remove();
    active=!!selection().trim();
    pick.textContent=active?'Вложить выделенное':'Вложить…';
    pick.ariaLabel=pick.title=active?'Вложить выделенное (Ctrl+Enter)':normal;
  }
  const visible=()=>dialog.open && !signal.aborted && pick.isConnected;
  function draft(part){
    if(part && visible()){dialog.close();attach(part)}
  }
  function alertUser(text){
    warning?.remove();
    warning=document.createElement('span');
    warning.className='fx-error';
    warning.setAttribute('role','alert');
    warning.textContent=text;
    head.append(warning);
  }
  async function choose(){
    if(!visible()||pick.disabled)return;
    const value=selection();
    if(value.trim()){
      const bytes=s=>new TextEncoder().encode(s).length;
      if(bytes(value)>8192)return alertUser('Выделено больше 8 КиБ. Сократите фрагмент.');
      if(/[\x00-\x08\x0b\x0c\x0e-\x1f\x7f-\x9f]/.test(value))return alertUser('В выделении есть управляющие символы.');
      const label=name+'.selection.txt';
      return draft({name:bytes(label)<=255?label:'selection.txt',text:value});
    }
    if(active)return refresh();
    pick.disabled=true;
    try{
      const prepare=await loadModule('attachment');
      if(visible())draft(await prepare(new File([text],name),loadModule,line));
    }catch(e){if(visible())alertUser(e.message)}
    finally{pick.disabled=false}
  }
  pick.onmousedown=e=>{if(active)e.preventDefault()};
  document.addEventListener('selectionchange',refresh,{signal});
  document.addEventListener('keydown',e=>{
    if(e.key==='Enter'&&(e.ctrlKey||e.metaKey)&&!e.altKey&&!e.isComposing&&!e.repeat &&
       visible() && document.querySelectorAll('dialog[open]').length===1 &&
       selection().trim()){
      e.preventDefault();
      choose();
    }
  },{signal});
  refresh();
};
