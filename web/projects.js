// The user may insert an address or a page summary without the path column.
window.projects=async(id,request,field,act,loadModule,choose)=>{
  if(document.querySelector('dialog[open]'))return;
  if(!document.getElementById('projects-style')){
    const css=document.createElement('link');
    css.id='projects-style';css.rel='stylesheet';css.href='./projects.css';
    document.head.append(css);
  }
  function el(root,tag,text=''){
    const node=document.createElement(tag);
    node.textContent=text;root.append(node);return node;
  }
  function button(root,text,onclick,label){
    const b=el(root,'button',text);
    if(label)b.setAttribute('aria-label',label);
    b.onclick=onclick;return b;
  }
  const names={queued:'В очереди',running:'В работе',pausing:'Ставится на паузу',paused:'На паузе',cancelling:'Отменяется',blocked_on_budget:'Лимит расходов',done:'Готово',partial:'Частично',blocked:'Заблокировано',failed:'Ошибка',cancelled:'Отменено',empty:'Нет задач',unavailable:'Нет данных'};
  const ctrl=new AbortController();
  const d=el(document.body,'dialog');
  d.className='palette projects';d.setAttribute('aria-label','Проекты');
  d.onclose=()=>{ctrl.abort();d.remove()};
  const top=el(d,'header');
  el(top,'h2','Проекты');
  button(top,'×',()=>d.close(),'Закрыть проекты');
  const help=el(d,'p','«Спросить» добавит адрес в черновик. Ответ по @номеру — только чтение файлов, без памяти проекта.');
  help.hidden=!act;
  el(d,'small',window.peers?.last||'Узлы не проверялись в этой вкладке');
  const counts=el(d,'p');
  const list=el(d,'section');
  list.setAttribute('aria-live','polite');
  const paging=el(d,'div');
  const actions=el(d,'div');
  actions.hidden=!act;
  const summary=button(actions,'Сводка в вопрос',()=>{});
  summary.hidden=true;
  let busy=false;
  async function send(command){
    if(busy)return;
    busy=true;
    try{await act(id,'reply',command);d.close()}
    catch(e){help.textContent=e.message}
    finally{busy=false}
  }
  function ask(key){
    if(busy||!field.isConnected||field.disabled)return;
    field.value=key+' '+field.value.replace(/^@\S+\s*/u,'');
    field.dispatchEvent(new Event('input',{bubbles:true}));
    d.close();field.focus();
  }
  button(actions,'Добавить папку',()=>send('/project open'));
  button(actions,'Настроить текущую папку',()=>send('/project here'));
  button(actions,'Новый проект',async()=>{d.close();(await loadModule('newProject'))(id,request,choose)});
  async function load(page){
    if(busy)return;
    busy=true;
    summary.hidden=true;
    counts.textContent='';
    list.textContent='Загружаем проекты…';paging.replaceChildren();
    try{
      const data=await request({id,projects:page},ctrl.signal,'settings');
      if(!d.open)return;
      counts.textContent='В работе · '+data.rows.filter(r=>r.state==='running').length+
        ' · Ждут решения · '+data.rows.filter(r=>r.attention).length;
      list.replaceChildren();
      const lines=[];
      for(const row of data.rows){
        if(!/^\d+$/.test(row.id))continue;
        const key='@'+row.id,current=row.id==='0',a=el(list,'article');
        const info=el(a,'div');
        el(info,'strong',row.label||row.path);
        const need={input:'Нужен ответ',approval:'Нужно разрешение',trust:'Нужно доверие',unknown_outcome:'Проверьте результат'}[row.attention];
        el(info,'small',key+(current?' · Текущий':'')+' · '+(row.available?names[row.state]:'Папка недоступна')+(need?' · '+need:''));
        if(row.path.length>44){
          const path=el(info,'details');
          el(path,'summary','… '+row.path.split(/[/\\]/).slice(-2).join(' / ')).title=row.path;
          el(path,'p',row.path);
        }else el(info,'p',row.path);
        if(row.scheduleError)el(info,'small','Расписание недоступно');
        if(row.next){
          const {date,status,job}=row.next;
          const t=el(info,'time','#'+job+' · '+status+' · '+date.split('[')[0].replace('T',' '));
          t.dateTime=date.split('[')[0];
        }
        if(!act)continue;
        const tools=el(a,'div');
        const here=current&&!data.general;
        if(here&&need)button(tools,'Продолжить',()=>send('/resume'),'Продолжить '+key);
        else button(tools,here?'Выбран':'Открыть',()=>send(current?'/back':'/project '+row.id),'Открыть '+key).disabled=!row.available||here;
        button(tools,'Спросить',()=>ask(key),'Спросить '+key).disabled=!row.available;
        lines.push([info.querySelector('small').textContent,row.label,info.querySelector('time')?.textContent].filter(Boolean).join(' · '));
      }
      summary.hidden=!data.general||!lines.length;
      summary.disabled=!act||/^\s*[@/]/.test(field.value);
      summary.title='Добавить названия и состояние проектов с этой страницы без путей';
      summary.onclick=()=>{
        if(busy||!field.isConnected||field.disabled)return;
        const text=field.value+(field.value?'\n\n':'')+'Сводка по проектам · страница '+(page+1)+'\n'+lines.join('\n');
        if(text.length>32768){help.textContent='Сократите черновик.';return}
        field.value=text;
        field.dispatchEvent(new Event('input',{bubbles:true}));
        d.close();field.focus();
      };
      list.scrollTop=0;
      if(page||data.more){
        button(paging,'Назад',()=>load(page-1)).disabled=!page;
        el(paging,'small','Страница '+(page+1));
        button(paging,'Дальше',()=>load(page+1)).disabled=!data.more;
      }
    }catch{
      list.textContent='Не удалось прочитать список. ';
      button(list,'Повторить',()=>load(page));
    }finally{busy=false}
  }
  d.showModal();await load(0);
};
