// Read-only view of the existing map. Paths and signatures are text, never HTML or links.
window.wiki=async(parent,id,request,el)=>{
  if(!parent.open||document.querySelector('.wiki'))return;
  if(!document.getElementById('wiki-css')){
    const css=el(document.head,'link');
    css.id='wiki-css';css.rel='stylesheet';css.href='./wiki.css';
  }
  const d=el(document.body,'dialog','','palette prefs wiki');
  d.setAttribute('aria-label','Вики кода');
  d.onclose=()=>d.remove();
  d.onkeydown=e=>e.stopPropagation();
  const top=el(d,'header');
  el(top,'h2','Вики кода');
  const close=el(top,'button','×');
  close.setAttribute('aria-label','Закрыть вики');
  close.onclick=()=>d.close();
  el(d,'p','Снимок ZeroAIMemory. Исходники не отправляются. Загрузка карты не запускает модель.');
  const form=el(d,'form');
  const field=(root,title)=>{
    const label=el(root,'label',title);
    const input=el(label,'input');
    input.type='search';input.autocomplete='off';input.spellcheck=false;
    return input;
  };
  const path=field(form,'Папка в решении');
  path.placeholder='Весь проект';path.maxLength=1024;
  const go=el(form,'button','Открыть','primary');
  const root=el(form,'button','Весь проект');root.type='button';
  const status=el(d,'p');status.setAttribute('role','status');
  const view=el(d,'section');
  const age=s=>s==null?'':s<60?' · менее минуты назад':
    s<3600?' · '+Math.floor(s/60)+' мин назад':s<86400?' · '+Math.floor(s/3600)+' ч назад':' · '+Math.floor(s/86400)+' дн. назад';
  const load=async area=>{
    path.value=area;
    view.replaceChildren();status.textContent='Читаю карту кода…';
    path.disabled=go.disabled=root.disabled=true;
    try{
      const data=await request({id,action:'wiki',area:area||undefined},undefined,'memory');
      if(!d.open)return;
      if(data.error){status.textContent=data.error;return}
      const {files,edges}=data;
      status.textContent=data.name+' · файлов '+data.total+(data.symbols==null?'':' · символов '+data.symbols)+age(data.age);
      if(!files.length){el(view,'p','В выбранной папке нет доступных файлов карты.');return}
      const filter=field(view,'Поиск в подборке');
      filter.placeholder='Имя файла или символа';
      const count=el(view,'p');
      const list=el(view,'section');
      const rows=files.map((f,i)=>{
        const item=el(list,'details');
        const title=el(item,'summary',f.path);
        el(title,'small',[f.lang,f.symbols.length+' симв.'].filter(Boolean).join(' · '));
        const folder=f.path.slice(0,Math.max(0,f.path.lastIndexOf('/')));
        if(folder&&folder!==area){
          el(item,'button','Открыть папку '+folder).onclick=()=>load(folder);
        }
        if(!f.symbols.length)el(item,'p','В этой подборке нет символов файла.');
        for(const s of f.symbols){
          const line=el(item,'div');
          el(line,'strong',s.name);
          el(line,'small',[s.kind,s.line?'стр. '+s.line:''].filter(Boolean).join(' · '));
          if(s.signature&&s.signature!==s.name)el(line,'code',s.signature);
        }
        const links=new Set();
        for(const [a,b] of edges)if(a===i||b===i)links.add(a===i?b:a);
        if(links.size){
          el(item,'h3','Связанные файлы');
          for(const j of links)el(item,'button',files[j].path).onclick=()=>{
            filter.value='';filter.oninput();
            rows[j].open=true;
            rows[j].firstChild.focus();
            rows[j].scrollIntoView({block:'start'});
          };
        }
        return item;
      });
      filter.oninput=()=>{
        const q=filter.value.trim().toLowerCase();
        let n=0;
        files.forEach((f,i)=>{
          const matches=f.symbols.some(s=>s.name.toLowerCase().includes(q));
          rows[i].hidden=!matches&&!f.path.toLowerCase().includes(q);
          rows[i].open=!!q&&matches;
          if(!rows[i].hidden)n++;
        });
        count.textContent='Показано '+n+' из '+files.length+' файлов подборки. Карта содержит до 40 файлов по значимости и часть их символов.';
      };
      filter.oninput();
      rows[0].open=true;
      d.scrollTop=0;
    }catch{status.textContent='Откройте настройки заново.'}
    finally{path.disabled=go.disabled=root.disabled=false}
  };
  form.onsubmit=e=>{e.preventDefault();load(path.value.trim().replace(/\/+$/,''))};
  root.onclick=()=>load('');
  d.showModal();
  await load('');
};
