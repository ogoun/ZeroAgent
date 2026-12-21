// Only a deliberate selection may open a file. Results contain names, never file contents.
window.finder=(owner,add,request,initial,open,failure)=>{
  if(document.querySelector('dialog.finder[open]'))return;
  const dialog=add(document.body,'dialog','','palette finder');
  dialog.setAttribute('aria-label','Файлы проекта');
  const bar=add(dialog,'div'), input=add(bar,'input');
  input.setAttribute('aria-label','Найти по имени или пути');
  input.placeholder='Имя или путь во всём проекте';
  input.autocomplete='off';
  input.spellcheck=false;
  input.maxLength=256;
  input.value=initial.slice(0,256);
  add(bar,'button','Esc').onclick=()=>dialog.close();
  const status=add(dialog,'p');
  status.setAttribute('role','status');
  const list=add(dialog,'section');
  function report(text){
    status.hidden=!text;
    status.textContent=text;
  }
  let timer, pending, index;
  const close=()=>dialog.close();
  owner.addEventListener('close',close);
  dialog.onclose=()=>{
    clearTimeout(timer);
    pending?.abort();
    owner.removeEventListener('close',close);
    dialog.remove();
  };
  async function search(){
    const term=input.value.trim();
    if(!term||pending||list.firstChild||!owner.open||!dialog.open)return;
    const run=pending=new AbortController();
    try{
      const data=await request('find',term,run.signal);
      if(run.signal.aborted||!owner.open||!dialog.open)return;
      if(data.untrusted){close();failure(data);return}
      if(!data.files)throw Error();
      for(const path of data.files){
        const row=add(list,'button');
        const i=path.lastIndexOf('/')+1;
        add(row,'span',path.slice(i),'fx-filename');
        if(i)add(row,'code',path.slice(0,i));
        row.title=path;
        row.onclick=()=>{close();if(owner.open)open(path)};
      }
      index=0;
      if(list.firstChild)list.firstChild.className='selected';
      report(data.truncated?'Показана часть результатов. Уточните запрос.':
        list.firstChild?'':'Совпадений нет');
    }catch{if(!run.signal.aborted)report('Не удалось выполнить поиск.')}
    finally{if(pending===run)pending=null}
  }
  input.oninput=()=>{
    clearTimeout(timer);
    pending?.abort();
    pending=null;
    list.replaceChildren();
    report(input.value.trim()?'Ищу файлы…':'Укажите часть имени файла или пути.');
    if(input.value.trim())timer=setTimeout(search,300);
  };
  dialog.onkeydown=e=>{
    if(e.isComposing)return;
    if(e.key==='Escape'){e.preventDefault();close();return}
    const items=list.children;
    if(e.key==='Enter' && e.target===input){
      e.preventDefault();
      if(items.length)items[index].click();
      else {clearTimeout(timer);search()}
    }
    if(items.length && ['ArrowDown','ArrowUp'].includes(e.key)){
      e.preventDefault();
      items[index].className='';
      index=(index+(e.key==='ArrowDown'?1:-1)+items.length)%items.length;
      input.focus();
      items[index].className='selected';
      items[index].scrollIntoView({block:'nearest'});
    }
  };
  dialog.showModal();
  input.focus();
  input.select();
  input.oninput();
};
