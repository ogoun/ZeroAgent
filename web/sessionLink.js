// The menu has already reserved a tab during the click. No URL from chat is used.
window.sessionLink=async(id,request,tab)=>{
  const {link}=await request({id,action:'session'},undefined,'memory');
  const url=link&&new URL(link);
  if(url&&(!/^https?:$/.test(url.protocol)||url.username||url.password||!url.hash.startsWith('#/sessions/')))throw Error();
  if(url&&tab&&!tab.closed){
    tab.location.replace(url.href);
    return;
  }
  tab?.close();
  const box=document.createElement('dialog');
  box.className='palette';
  box.onclose=()=>box.remove();
  const note=document.createElement('p');
  note.textContent=url?'Браузер заблокировал новую вкладку.':'Для этой задачи пока нет подтверждённой ссылки на сеанс ZeroAIMemory.';
  box.append(note);
  if(url){
    const a=document.createElement('a');
    a.href=url.href;a.rel='noopener noreferrer';a.target='_blank';
    a.textContent='Открыть сеанс';a.onclick=()=>box.close();box.append(a);
  }
  const close=document.createElement('button');
  close.textContent='Закрыть';close.onclick=()=>box.close();box.append(close);
  document.body.append(box);box.showModal();
};
