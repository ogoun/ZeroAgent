// Project journal views share the trusted reader. Outside entries are labels only.
window.fileRecords=async options=>{
  const {view,related,body,button,add,message,filter,load,time,show,loadModule}=options;
  if(view==='outside'){
    const box=add(body,'div','','fx-card');
    button(box,'← К файлам','',()=>show('files'),'fx-link').focus();
    add(box,'h2','Вне проекта');
    add(box,'p','Здесь видны попытки доступа к файлам и папкам за пределами проекта. Полные пути и содержимое скрыты.');
    const wait=message(box,'Проверяю журнал…');
    const data=await load('outside');
    if(!data)return;
    wait.remove();
    if(!data.rows)return message(box,'Журнал недоступен');
    if(!data.rows.length)return message(box,'Обращений за пределы проекта пока нет');
    if(data.limited)add(box,'p','Показаны только последние обращения.');
    const labels={read:'Чтение',write:'Запись',exec:'Запуск'};
    for(const item of data.rows){
      const row=add(box,'div','','fx-point');
      const meta=add(row,'div');
      add(meta,'time',time(item.at));
      add(meta,'strong',labels[item.access]);
      add(meta,'span',item.name||'Имя скрыто','fx-changed');
      add(row,'small','№ '+item.seq);
    }
    return;
  }
  const card=add(body,'div','','fx-card');
  if(related){
    button(card,'← К файлу','',()=>show('files'),'fx-link').focus();
    add(card,'h2','Снимок перед правкой · '+related.row.name);
    add(card,'p',related.snapshot?'Копия перед сохранением в редакторе.':'Изменение № '+related.seq+'. Просмотр не меняет файлы.');
  }else{
    add(card,'h2','Контрольные точки');
    add(card,'p','Копия содержит только затронутые файлы. Нажмите «Сравнить» или Enter и выберите изменения для возврата. ↑ ↓ — выбор файла.');
  }
  const pending=message(card,'Ищу снимки…');
  const data=await load('checkpoints');
  if(!data)return;
  pending.remove();
  if(!data.points)return message(card,'Не удалось прочитать снимки.');
  const choices=[];
  function entry(list,point,match=''){
      const line=add(list,'div','','fx-point');
      const meta=add(line,'div');
      if(point.note?.at)add(meta,'time',time(point.note.at));
      add(meta,'strong',point.kind==='git'?'Снимок Git · '+point.commit.slice(0,10):'Копия файлов');
      for(const path of point.note?.files||[]){
        const compare=button(meta,'','Сравнить '+path,async()=>{
          try{
            const open=await loadModule('fileCompare');
            if(compare.isConnected)open(options,point.id,path);
          }catch{message(meta,'Сравнение недоступно')}
        },'fx-compare');
        if(path.toLowerCase().includes(match))choices.push(compare);
        add(compare,'span',path,'fx-changed');
        add(compare,'span','Сравнить');
      }
      const code=add(meta,'code',point.id);
      const copy=button(line,'Копировать номер','',async()=>{
        try{await navigator.clipboard.writeText(point.id);copy.textContent='Скопировано'}
        catch{getSelection()?.selectAllChildren(code);copy.textContent='Нажмите Ctrl+C'}
      });
  }
  if(related){
    const point=data.points.find(p=>related.snapshot?p.id===related.snapshot:p.note?.changes.includes(related.seq));
    if(point)entry(card,point);
    else message(card,'Не удалось связать правку с доступным снимком. Возможно, он пропущен или удалён.');
    button(card,'Все контрольные точки','',()=>show('checkpoints'),'fx-link');
    return;
  }
  if(!data.points.length)return message(card,'В проекте пока нет контрольных точек');
  const input=filter(card,'Найти по файлу, номеру или коммиту');
  const list=add(card,'div','','fx-points');
  card.onkeydown=e=>{
    if(e.isComposing||e.altKey||e.ctrlKey||e.metaKey||e.shiftKey)return;
    const first=e.target===input;
    const i=choices.indexOf(e.target);
    if(!first&&i<0)return;
    if(first&&e.key==='Enter'){
      e.preventDefault();
      if(!e.repeat){choices[0]?.focus();choices[0]?.click()}
    }
    if(e.key==='ArrowDown'||e.key==='ArrowUp'){
      e.preventDefault();
      (e.key==='ArrowDown'?choices[i+1]:choices[i-1]||input)?.focus();
    }
  };
  input.oninput=()=>{
    list.replaceChildren();
    choices.length=0;
    const needle=input.value.toLowerCase().trim().replaceAll('\\','/');
    for(const point of data.points){
      if([point.id,point.commit].some(s=>s?.toLowerCase().includes(needle)))entry(list,point);
      else if(point.note?.files?.some(s=>s.toLowerCase().includes(needle)))entry(list,point,needle);
    }
    if(!list.firstChild)message(list,'Нет совпадений');
  };
  input.oninput();
  if(matchMedia('(pointer:fine)').matches)input.focus();
};
