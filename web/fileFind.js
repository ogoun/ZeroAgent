// Search is local to the already filtered preview. Keep the rendered view
// mounted so Esc returns to its exact position, even inside a Markdown file.
const style=document.createElement('link');
style.rel='stylesheet';
style.href='./fileFind.css';
document.head.append(style);
window.fileFind=({find,stage,text,name,lines,add,button,attach,dialog})=>{
  const main=stage.parentElement;
  const source=lines(text,true), saved=main.scrollTop;
  const panel=add(main,'div','','fx-find');
  const top=add(panel,'div');
  add(top,'strong',name);
  button(top,'×','Закрыть поиск по файлу',()=>{
    panel.remove();
    main.scrollTop=saved;
    find.focus({preventScroll:true});
  },'fx-find-close');
  const bar=add(panel,'div');
  const field=add(bar,'input');
  field.ariaLabel='Искать в тексте файла';
  field.placeholder='Поиск по исходному тексту';
  field.autocomplete='off';
  field.maxLength=128;
  const back=button(bar,'↑','Предыдущая строка с совпадением',()=>move(-1));
  const next=button(bar,'↓','Следующая строка с совпадением',()=>move(1));
  const info=add(panel,'div');
  const status=add(info,'span');
  status.setAttribute('role','status');
  const apply=attach&&button(info,'Вложить строку','',()=>{
    if(!value||!dialog.open)return;
    dialog.close();
    attach(value);
  },'fx-link');
  if(apply)apply.title='Вложить строку в черновик (Ctrl+Enter)';
  const view=add(panel,'div','','fx-stage');
  const pre=add(view,'pre');
  let hits=[],index=0,value;
  function move(delta){
    index=(index+delta+hits.length)%hits.length;
    render();
  }
  function render(){
    value=null;
    next.disabled=back.disabled=hits.length<2;
    if(apply)apply.disabled=true;
    const line=hits[index];
    if(!line){
      status.textContent=field.value?'Нет совпадений':'Enter ↓ · Shift+Enter ↑';
      pre.textContent=text;
      return;
    }
    const [start,end]=source.span(line);
    pre.replaceChildren(text.slice(0,start));
    const mark=add(pre,'mark',text.slice(start,end));
    pre.append(text.slice(end));
    mark.scrollIntoView({block:'center'});
    status.textContent='Строка '+line+' · '+(index+1)+' из '+hits.length;
    if(!apply)return;
    try{
      const part=source.select(line);
      if(/[\x00-\x08\x0b\x0c\x0e-\x1f\x7f-\x9f]/.test(part.text))throw new Error('В строке есть управляющие символы.');
      const label=name+'.'+part.suffix;
      value={name:new TextEncoder().encode(label).length<=255?label:part.suffix,text:part.text};
      apply.disabled=false;
    }catch(e){status.textContent+=' · '+e.message}
  }
  field.oninput=()=>{
    hits=source.find(field.value,true);
    index=0;
    render();
  };
  field.onkeydown=e=>{
    if(e.isComposing||e.altKey)return;
    if(e.key==='Enter'||e.key==='ArrowDown'||e.key==='ArrowUp'){
      e.preventDefault();
      if(e.key==='Enter'&&(e.ctrlKey||e.metaKey)){if(!e.repeat)apply?.click();return}
      if(hits.length>1)move(e.shiftKey||e.key==='ArrowUp'?-1:1);
    }
  };
  field.oninput();
  field.focus();
};
