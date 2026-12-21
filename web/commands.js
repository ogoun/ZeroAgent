// The menu and the palette share the same actions and availability rules.
window.commands=(_,request,{groups,available,general,send})=>{
  if(document.querySelector('dialog[open]'))return;
  function add(parent,tag,text){
    const node=document.createElement(tag);
    if(text)node.textContent=text;
    parent.append(node);
    return node;
  }
  const dialog=add(document.body,'dialog');
  dialog.className='palette commands';
  dialog.setAttribute('aria-label','Команды');
  dialog.onclose=()=>dialog.remove();
  const bar=add(dialog,'div'), input=add(bar,'input');
  input.setAttribute('aria-label','Поиск команды');
  input.placeholder='Найти команду…';
  input.autocomplete='off';
  add(bar,'button','Esc').onclick=()=>dialog.close();
  const list=add(dialog,'section');
  const all=[
    ['◎',general?'К проекту':'Общий разговор',general?'/back':'/chat'],
    ...groups.flatMap(([,items])=>items),
    ['?','Все команды','/help']
  ].filter(([,label,cmd])=>available(cmd));
  let index;
  function filter(){
    list.replaceChildren();
    index=0;
    for(const [icon,label,cmd] of all){
      if(!(label+' '+cmd).toLowerCase().includes(input.value.trim().toLowerCase()))continue;
      const button=add(list,'button');
      add(button,'span',icon).setAttribute('aria-hidden','true');
      button.append(label);
      add(button,'code',cmd);
      button.onclick=()=>{dialog.close();send(cmd)};
    }
    if(!list.firstChild)add(list,'p','Совпадений нет');
    else list.firstChild.className='selected';
  }
  input.oninput=filter;
  dialog.onkeydown=e=>{
    if(e.isComposing)return;
    const items=list.querySelectorAll('button');
    if(!items.length)return;
    if(e.key==='Enter'&&e.target===input){
      e.preventDefault();
      items[index].click();
    }
    if(e.key==='ArrowDown'||e.key==='ArrowUp'){
      e.preventDefault();
      items[index].className='';
      index=(index+(e.key==='ArrowDown'?1:-1)+items.length)%items.length;
      input.focus();
      items[index].className='selected';
      items[index].scrollIntoView({block:'nearest'});
    }
  };
  filter();
  dialog.showModal();
  input.focus();
};
