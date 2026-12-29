const groups = session=>[
    ['Проекты', [['✓','Настроить текущую папку','/project here'],['+','Новый проект','/project draft'],['+','Пустая папка','/project new']]],
    ['Разговор', [['+','Новый диалог','/new'],['✓','Составить план','/plan'],['◷','История','/history'],['↻','Продолжить','/resume'],['≡','Ход работы','/progress'],['▤','Журнал событий','/journal'],['◴','Расходы','/cost']]],
    ['Проект', [['⌁',session.entry,'/memory project'],['▤','Файлы','/files'],['▥','Проверить обновления базы','/migrations'],['◷','Контрольные точки','/checkpoints'],['✓','Команды проекта','/checks'],['◇','Доверие','/trust'],['▱','Навыки','/skills'],['▤','Утилиты','/utilities'],['◎','Модель','/model'],['✓','Сохранить режим','/mode save']]],
    ['Модель', [['≡','Состав контекста','/inspect'],['✓','План и проверки','/evidence'],['◴','Метрики ответа','/stats'],['↗','Сетевые запросы','/network'],['▥','Ресурсы','/resources']]],
    ['Расписание', [['◷','Задания','/schedule'],['◉','Планировщик','/schedule status'],['▦','Календарь','/schedule calendar'],['◇','Проверить даты','/schedule preview'],['+','Добавить задание','/schedule add'],['≡','Журнал запусков','/schedule history']]],
    ['ZeroAIMemory', [['◉','Состояние','/memory status'],['⌁','Подключить','/memory setup'],['◇','Решение проекта','/memory bind'],['↓','Только чтение','/memory read'],['⇅','Полный доступ','/memory full'],['◴','Расход памяти','/cost memory'],['◷','История памяти','/memory activity'],['↗','Сеанс в ZeroAIMemory','/memory session'],['≡','Очередь памяти','/memory outbox'],['↑','Отправить очередь','/memory retry'],['○','Выключить','/memory off']]]
  ];

// Room ids select conversations, never paths. Render all labels as text.
function tree(root,request,current,choose,addProject){
  const element=(parent,tag,text='')=>{
    const e=document.createElement(tag);e.textContent=text;parent.append(e);return e;
  };
  const button=element(root,'button');
  button.title='/projects';
  button.setAttribute('aria-expanded','false');
  const icon=element(button,'span','▸');icon.setAttribute('aria-hidden','true');
  button.append('Все проекты');
  const badge=element(button,'small');badge.role='status';
  const branch=element(root,'section');
  branch.hidden=true;
  const list=element(branch,'div');
  const more=element(branch,'button','Дальше');
  const add=element(branch,'button','+ Добавить папку');
  add.title='/project open';
  add.onclick=addProject;
  const error=element(branch,'small');error.role='alert';
  let alive=true,busy=false,page=0,rows=[],sessions=[],timer,last='',versionId=0;
  const post=body=>request(body,undefined,'rooms');
  const waiting=r=>r.state==='input'||r.state==='approval'||!!r.attention;
  const inUse=r=>!!r.room||r.room==='';
  function removeProject(r,id){
    if(busy)return;
    const d=element(document.body,'dialog');
    d.className='forget-project';
    const title=element(d,'h2','Удалить проект из списка?');
    title.id='forget-title';d.setAttribute('aria-labelledby',title.id);
    element(d,'strong',r.label||r.path);
    element(d,'small',r.path);
    element(d,'p','Папка, история, расписания и данные ZeroAIMemory сохранятся. Вернуть проект можно через «Добавить папку».');
    const buttons=element(d,'div');
    const cancel=element(buttons,'button','Отмена');
    const remove=element(buttons,'button','Удалить из списка');
    cancel.autofocus=true;
    cancel.onclick=()=>d.close();
    d.onclose=()=>d.remove();
    remove.onclick=async()=>{
      if(busy||!alive)return;
      busy=true;error.textContent='';
      d.close();
      try{
        const reply=await post({op:'forget',id,path:[...r.path].slice(0,512).join('')});
        if(!alive)return;
        if(reply.busy){
          error.textContent='Дождитесь завершения задачи в этом проекте.';
          return;
        }
        rows=rows.filter(item=>item.path!==r.path);
        sessions=sessions.filter(item=>item.path!==r.path);
        last='';draw();
        await refresh();
        // Deleting an earlier row changes the offset of every later page.
        if(!more.hidden){
          const data=await post({op:'list',page});
          rows.push(...data.rows.filter(item=>!rows.some(r=>r.id===item.id)));
          more.hidden=!data.more;draw();
        }
        button.focus({preventScroll:true});
      }catch{error.textContent='Список изменился. Откройте «Все проекты» заново.'}
      finally{busy=false}
    };
    d.showModal();
  }
  function draw(){
    const need=sessions.filter(waiting).length;
    badge.textContent=need?'● '+need:'';
    badge.title=need?'Нужен ответ':'';
    document.querySelector('.toggle')?.classList.toggle('needs-reply',!!need);
    if(branch.hidden)return;
    const visible=r=>r.saved!==null||!['ready','paused','closed'].includes(r.state);
    const items=rows.map(r=>({...r,...sessions.find(s=>r.path===s.path)})).filter(visible);
    for(const s of sessions)if(visible(s)&&!items.some(r=>r.path===s.path))
      items.push({...s,available:true,label:s.path.split(/[/\\]/).pop()});
    const version=JSON.stringify([items.map(({cursor,...r})=>r),current()]);
    if(last===version)return;
    last=version;
    const focus=list.contains(document.activeElement)?document.activeElement.title:null;
    list.replaceChildren();
    for(const r of items.sort((a,b)=>Number(waiting(b))-Number(waiting(a)))){
      const row=element(list,'div');
      row.className='catalog-row';
      const b=element(row,'button');
      b.title=r.path;b.disabled=!r.available;
      b.dataset.project=r.id??'';
      if(r.room===current())b.setAttribute('aria-current','page');
      const duplicate=r.label&&items.some(other=>other!==r&&other.label===r.label);
      element(b,'div',duplicate?r.path:r.label||r.path);
      const state=({input:'Нужен ответ',approval:'Нужно разрешение',running:'В работе',ready:'Готов к работе',paused:'На паузе',blocked:'Заблокировано',failed:'Ошибка'})[r.state];
      const need=({input:'Нужен ответ',approval:'Нужно разрешение',trust:'Нужно доверие',unknown_outcome:'Проверьте результат'})[r.attention];
      const label=[!r.available?'Папка недоступна':state,need,r.model].filter(Boolean).join(' · ');
      if(label)element(b,'small',label);
      if(waiting(r))b.className='attention';
      b.onclick=async()=>{
        if(busy)return;
        busy=true;
        try{
          const key=r.id!=null&&r.project?(await post({op:'open',id:Number(r.id),project:r.project})).room:r.room;
          if(alive){choose(key);last='';await refresh()}
        }catch{error.textContent='Не удалось открыть проект.'}
        finally{busy=false}
      };
      if(focus===b.title)b.focus({preventScroll:true});
      const id=r.saved??(r.id!=='0'?r.id:null);
      if(id){
        const remove=element(row,'button','×');
        remove.className='unlist';
        remove.title='Удалить из списка'+' · '+(r.label||r.path);
        remove.setAttribute('aria-label',remove.title);
        remove.disabled=inUse(r)&&!['ready','paused'].includes(r.state);
        if(remove.disabled)remove.title='Дождитесь завершения задачи в этом проекте.';
        remove.onclick=()=>removeProject(r,id);
      }
    }
  }
  async function refresh(){
    const version=++versionId;
    clearTimeout(timer);
    try{
      const data=await post({op:'status'});
      if(!alive||version!==versionId)return;
      sessions=data.rows;draw();
    }catch{last=''}
    finally{if(alive&&version===versionId)timer=setTimeout(refresh,document.hidden?10000:2000)}
  }
  async function load(n){
    if(busy)return;
    busy=true;error.textContent='';
    try{
      const data=await post({op:'list',page:n});
      rows=n?rows.concat(data.rows.filter(item=>!rows.some(r=>r.id===item.id))):data.rows;
      page=n;more.hidden=!data.more;last='';
      await refresh();
    }catch{error.textContent='Не удалось открыть проект.'}
    finally{busy=false}
  }
  more.onclick=()=>load(page+1);
  button.onclick=()=>{
    branch.hidden=!branch.hidden;
    button.setAttribute('aria-expanded',String(!branch.hidden));
    icon.textContent=branch.hidden?'▸':'▾';
    if(!branch.hidden)load(0);
  };
  refresh();
  return ()=>{alive=false;clearTimeout(timer)};
}

function component(node,text,open,remote){
  const q=JSON.parse(text),topic=q.topic;
  if(remote&&['relay','devices'].includes(topic))return;
  const name={relay:'Relay',devices:q.propose==='remove'?'Удалить устройство':q.propose?'Сбросить сеанс':'Relay',nodes:'Узлы',models:'Модель',memory:'Память',schedules:'Расписание',permissions:'Настройки'}[topic];
  if(!name)return;
  node.textContent=name+' ↗';
  node.onclick=()=>open(topic,q);
}

window.projectNav={groups,tree,component};
