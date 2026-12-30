// The optional session link is verified locally against the active UI profile.
const css=document.createElement('link');
css.rel='stylesheet';
css.href='./memoryHistory.css';
document.head.append(css);

window.memoryHistory=(post,data,add,parent,sources)=>{
  if(parent?!parent.isConnected||!parent.closest('dialog[open]'):document.querySelector('dialog[open]'))return;
  const d=add(document.body,'dialog','','palette zam mh');
  d.setAttribute('aria-label','История памяти');
  const top=add(d,'header');
  add(top,'h2','История памяти');
  const close=add(top,'button','×');
  close.setAttribute('aria-label','Закрыть историю памяти (Esc)');
  close.onclick=()=>d.close();
  d.onclose=()=>d.remove();
  const id=add(d,'p');
  const tabs=add(d,'div','','mh-tabs');
  const choices=[['','Все'],['recall','Подсказки'],['read','Чтение'],['write','Запись'],['connection','Связь']];
  const status=add(d,'p');
  status.setAttribute('role','status');
  const list=add(d,'section');
  list.tabIndex=0;
  const bar=add(d,'footer');
  const reset=add(bar,'button','Обновить');
  const back=add(bar,'button','Новее');
  const next=add(bar,'button','Раньше');
  let group='';
  const cursors=[undefined];
  const filters=choices.map(([key,title])=>{
    const button=add(tabs,'button',title);
    button.onclick=()=>{group=key;render()};
    return [button,key];
  });
  function render(){
    const rows=data.rows||[];
    id.textContent=data.run?'Запуск '+data.run:'Последний запуск';
    if(data.session){
      const u=new URL(data.session);
      if(['http:','https:'].includes(u.protocol)&&!u.username&&!u.password&&!u.search&&
        /^#\/sessions\/za-[a-f0-9]{16}-[a-f0-9-]{36}$/.test(u.hash)&&u.hash.endsWith('-'+data.run)){
        const link=add(id,'a','Открыть сеанс на '+u.host+' ↗');
        link.href=u.href;
        link.target='_blank';
        link.rel='noopener noreferrer';
        window.projectNav?.sourceLinks(id,u,sources);
      }
    }
    for(const [button,key] of filters){
      button.setAttribute('aria-pressed',String(group===key));
      button.disabled=!!key&&!rows.some(row=>row.category===key)&&key!==group;
    }
    const selected=rows.filter(row=>!group||row.category===group);
    status.textContent=data.error||(!data.run?'В проекте ещё нет запусков.':
      !rows.length?'В журнале нет событий памяти.':
      'На странице '+selected.length+' из '+rows.length+' · сначала новые');
    list.replaceChildren();
    for(const row of selected){
      const entry=add(list,'article');
      add(entry,'strong',row.action);
      add(entry,'small','#'+row.seq+' · '+row.who);
      add(entry,'div',row.outcome+row.suffix);
    }
    list.scrollTop=0;
    reset.disabled=false;
    next.hidden=!data.next;
    back.hidden=cursors.length===1;
    next.disabled=back.disabled=false;
  }
  async function load(stack){
    next.disabled=back.disabled=reset.disabled=true;
    status.textContent='Читаю журнал…';
    try{
      const answer=await post({action:'activity',after:stack.at(-1)});
      if(!d.open)return;
      if(answer.error)throw Error();
      cursors.splice(0,cursors.length,...stack);
      data=answer;
      render();
    }catch{
      status.textContent='Не удалось обновить историю. Откройте её заново.';
      next.disabled=back.disabled=reset.disabled=false;
    }
  }
  next.onclick=()=>load([...cursors,data.next]);
  back.onclick=()=>load(cursors.slice(0,-1));
  reset.onclick=()=>{group='';load([undefined])};
  render();
  d.showModal();
};
