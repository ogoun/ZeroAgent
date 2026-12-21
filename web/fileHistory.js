// Related information is fetched only on explicit expansion. Never add it to chat.
window.fileHistory=options=>{
  const {dialog,parent,path,reopen,add,button,message,load,loadModule,time,fetchData,snap}=options;
  const bar=add(parent,'div','','fx-tabs');
  if(options.head){
    const quick=button(options.head,'Сравнить с Git','',async()=>{
      quick.disabled=true;
      try{
        const data=await load('commits',path);
        if(!quick.isConnected)return;
        if(data?.rows?.length)await openDiff(options.head,data.rows,0);
        else message(options.head,'Нет доступной версии Git.');
      }finally{quick.disabled=false}
    },'fx-link');
  }
  const box=add(parent,'div','','fx-history');
  box.hidden=true;
  const history=tab('История изменений',changes);
  tab('Коммиты Git',commits);
  const memory=tab('Записи памяти',async(refs,active)=>{
    refs.classList.add('fx-refs');
    try{
      const notes=await loadModule('fileNotes');
      if(active())await notes(options,memory,refs,active);
    }catch{if(active())message(refs,'Не удалось открыть записи')}
  });
  function tab(label,init){
    const node=button(bar,label,'',()=>{
      const show=node.ariaExpanded!=='true';
      for(const other of bar.children)other.ariaExpanded='false';
      box.hidden=!show;
      box.replaceChildren();
      if(!show)return;
      node.ariaExpanded='true';
      const view=add(box,'section');
      box.scrollTop=0;
      init(view,()=>view.isConnected);
    });
    node.ariaExpanded='false';
    return node;
  }
  async function commits(view){
    const pending=message(view,'Ищу коммиты…');
    const data=await load('commits',path);
    if(!view.isConnected || !data)return;
    pending.remove();
    if(!data.rows)return message(view,'История Git недоступна. Проверьте, что репозиторий локальный и есть хотя бы один коммит.');
    if(!data.rows.length)return message(view,'У этого пути нет коммитов в текущей ветке.');
    add(view,'p',(data.limited?'Последние 20 коммитов':'Коммиты')+' по текущему пути в этой ветке');
    for(const [i,item] of data.rows.entries()){
      const row=add(view,'div');
      add(row,'time',time(item.at));
      const hash=button(row,item.id.slice(0,9),'Скопировать хеш '+item.id,async()=>{
        try{
          await navigator.clipboard.writeText(item.id);
          hash.textContent='Скопировано';
          setTimeout(()=>hash.textContent=item.id.slice(0,9),1500);
        }catch{hash.textContent=item.id}
      },'fx-link');
      add(row,'span',item.title||'Без заголовка');
      button(row,'Сравнить','Сравнить с '+item.id.slice(0,9),()=>openDiff(row,data.rows,i),'fx-link');
    }
  }
  async function openDiff(row,rows,i){
    try{
      const compare=await loadModule('fileCompare');
      function open(index){
        if(!dialog.open || !row.isConnected || document.querySelectorAll('dialog[open]').length!==1)return;
        compare(options,rows[index].id,path,(box,top)=>{
          function step(delta,text,label){
            const next=index+delta;
            button(top,text,label,()=>{box.close();open(next)},'fx-close').disabled=!rows[next];
          }
          if(rows.length>1){
            step(1,'‹','Более ранний коммит');
            step(-1,'›','Более новый коммит');
          }
          const item=rows[index];
          return time(item.at)+' · '+(item.title||'Без заголовка');
        });
      }
      open(i);
    }catch{message(row,'Сравнение недоступно')}
  }
  async function changes(details){
    const pending=message(details,'Проверяю журнал…');
    const data=await load('history',path);
    if(!data || !details.isConnected)return;
    pending.remove();
    if(!data.changes)return message(details,'Журнал недоступен');
    add(details,'p',data.limited?'Последние 1 000 записей об изменении файлов в ZeroAgent':'Изменения, записанные ZeroAgent');
    if(!data.changes.length)message(details,'Нет записей для этого файла');
    for(const item of data.changes){
      const row=add(details,'div');
      add(row,'time',time(item.at));
      add(row,'code',item.snapshot?'Снимок перед ручной правкой':'Запуск '+item.run+' · № '+item.seq);
      if(item.seq)button(row,'Показать правку','',async()=>{
        try{
          const open=await loadModule('fileReplay');
          if(dialog.open && row.isConnected)open({dialog,add,button,fetchData,seq:item.seq});
        }catch{message(row,'Не удалось открыть правку')}
      },'fx-link');
      button(row,'Найти снимок','',()=>snap(item),'fx-link');
    }
  }
  if(reopen)history.click();
};
