import {contextCard,sourceLinks} from './contextCard.js';
import {draftStore} from './draftStore.js';
import {threads} from './threads.js';
import {confirmCorrection,finishRequests,stopEvent} from './receipts.js';
import {composerHistory} from './composerHistory.js';
import {copyReply} from './copyReply.js';
const groups = session=>[
    ['Проекты', [['✓','Настроить текущую папку','/project here'],['+','Новый проект','/project draft'],['+','Пустая папка','/project new']]],
    ['Активный проект', [['⌁',session.entry,'/memory project'],['▤','Файлы','/files'],['▧','Результаты','/results'],['▥','Проверить обновления базы','/migrations'],['◷','Контрольные точки','/checkpoints'],['✓','Команды проекта','/checks'],['◇','Доверие','/trust'],['▱','Навыки','/skills'],['▤','Утилиты','/utilities'],['◎','Модель','/model'],['✓','Сохранить режим','/mode save']]],
    ['Разговор', [['+','Очистить контекст','/new'],['✓','Составить план','/plan'],['◷','История','/history'],['↻','Продолжить','/resume'],['≡','Ход работы','/progress'],['▤','Журнал событий','/journal'],['◴','Расходы','/cost']]],
    ['Модель', [['≡','Состав контекста','/inspect'],['✓','План и проверки','/evidence'],['◴','Метрики ответа','/stats'],['↗','Сетевые запросы','/network'],['▥','Ресурсы','/resources']]],
    ['Расписание', [['◷','Задания','/schedule'],['◉','Планировщик','/schedule status'],['▦','Календарь','/schedule calendar'],['◇','Проверить даты','/schedule preview'],['+','Добавить задание','/schedule add'],['≡','Журнал запусков','/schedule history']]],
    ['ZeroAIMemory', [['◉','Состояние','/memory status'],['⌁','Подключить','/memory setup'],['◇','Решение проекта','/memory bind'],['↓','Только чтение','/memory read'],['⇅','Полный доступ','/memory full'],['◴','Расход памяти','/cost memory'],['◷','История памяти','/memory activity'],['↗','Сеанс в ZeroAIMemory','/memory session'],['≡','Очередь памяти','/memory outbox'],['↑','Отправить очередь','/memory retry'],['○','Выключить','/memory off']]]
  ];

// Room ids select conversations, never paths. Render all labels as text.
function tree(root,request,current,choose,addProject){
  const lastRoom=new Map();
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
    const here=sessions.find(s=>s.room===current());
    if(here)lastRoom.set(here.path,here.room);
    root.parentElement?.querySelector('.threads')?.update?.(sessions);
    const need=sessions.filter(waiting).length;
    badge.textContent=need?'● '+need:'';
    badge.title=need?'Нужен ответ':'';
    document.querySelector('.toggle')?.classList.toggle('needs-reply',!!need);
    if(branch.hidden)return;
    const visible=r=>r.saved!==null||!['ready','paused','closed'].includes(r.state);
    const primaries=sessions.filter(s=>!s.thread);
    const items=rows.map(r=>({...r,...primaries.find(s=>r.path===s.path)})).filter(visible);
    for(const s of primaries)if(visible(s)&&!items.some(r=>r.path===s.path))
      items.push({...s,available:true,label:s.path.split(/[/\\]/).pop()});
    for(const item of items){
      const peers=sessions.filter(s=>s.path===item.path);
      const urgent=peers.find(waiting)||peers.find(s=>s.state==='running');
      if(urgent)Object.assign(item,{state:urgent.state,attention:urgent.attention,model:urgent.model,since:urgent.since,urgentRoom:waiting(urgent)?urgent.room:null});
      item.selected=peers.some(s=>s.room===current());
    }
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
      if(r.selected)b.setAttribute('aria-current','page');
      const duplicate=r.label&&items.some(other=>other!==r&&other.label===r.label);
      element(b,'div',duplicate?r.path:r.label||r.path);
      const state=({input:'Нужен ответ',approval:'Нужно разрешение',running:'В работе',ready:'Готов к работе',paused:'На паузе',blocked:'Заблокировано',failed:'Ошибка'})[r.state];
      const need=({input:'Нужен ответ',approval:'Нужно разрешение',trust:'Нужно доверие',unknown_outcome:'Проверьте результат'})[r.attention];
      const label=[!r.available?'Папка недоступна':state,need,r.since&&waitTime(r.since),r.model].filter(Boolean).join(' · ');
      if(label)element(b,'small',label);
      if(waiting(r))b.className='attention';
      b.onclick=async()=>{
        if(busy)return;
        busy=true;
        try{
          const previous=sessions.find(s=>s.thread&&s.path===r.path&&s.room===lastRoom.get(r.path));
          const key=r.urgentRoom??(previous?previous.room:r.id!=null&&r.project?(await post({op:'open',id:Number(r.id),project:r.project})).room:r.room);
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

const starters = [
  ['Изучить проект', 'Покажи структуру и точку входа без правок.'],
  ['Проверить код', '/review Проверь изменения. Укажи ошибки, файлы и проверки.'],
  ['Найти в сети', '/skill research-with-citations Найди первоисточники по теме '],
];

function trainingSwitch(side,load,sheet){
  const button=document.createElement('button');
  button.type='button';
  button.className='learn-toggle';
  button.role='switch';
  button.setAttribute('aria-checked','false');
  button.setAttribute('aria-label','Режим обучения');
  button.title='Перейти в режим обучения';
  button.textContent='Обучение';
  side.append(button);
  let dismiss,warning;
  button.onclick=async()=>{
    button.disabled=true;
    warning?.remove();
    try{
      sheet('palette');
      sheet('training');
      const open=await load('training');
      if(button.isConnected&&!document.querySelector('dialog[open]'))dismiss=open(side,button);
    }catch{
      warning=document.createElement('small');
      warning.role='alert';
      warning.textContent='Не удалось открыть обучение. Повторите попытку.';
      button.before(warning);
    }finally{button.disabled=false}
  };
  return ()=>{dismiss?.();button.remove();warning?.remove()};
}

function append(node,tag,text){
  const element=document.createElement(tag);
  element.textContent=text;node.append(element);
  return element;
}
function receipt(node,item){
  const {tool,stop,result}=item;
  node.classList.toggle('failed',!!(item.rejected||item.unknown||result?.error));
  node.replaceChildren();
  if(stop){
    const action={correct:'Уточнение задания',resume:'Продолжение',cancel:'Отмена'}[stop.action]||'Пауза';
    append(node,'summary',action+(stop.worker?' исполнителя':'')+' · '+item.state);
    if(stop.worker)append(node,'small','Исполнитель '+stop.worker);
    append(node,'small','Команда '+stop.command);
  }else if(tool){
    append(node,'summary',tool.name+' · '+(result?.summary??(item.unknown?'Нет подтверждения':'В работе')));
    node.append(tool.operation||'',result?.issues||'');
    if(tool.detail)append(node,'code',tool.detail);
    if(result?.exit!=null)append(node,'p','Код выхода '+result.exit);
    append(node,'small','Запуск '+tool.run+' · #'+tool.seq+(result?.seq?' → #'+result.seq:''));
  }
}
function planInfo(node,plan){
  node.replaceChildren();
  const current=plan.items?.find(step=>step.status==='in_progress');
  if(current)append(node,'strong',current.step);
  if(plan.matches_approved===true)append(node,'strong','Утверждённый план совпадает');
  if(plan.matches_approved===false)append(node,'strong','Утверждённый план отличается').className='failed';
  if(plan.changes?.length){
    const changes=append(node,'div','');changes.className='plan-changes';
    for(const [i,t] of plan.changes.entries())append(changes,i?'div':'strong',t);
  }
}
function offline(rows,item,model){
  const accepted=rows.findLast(x=>x.kind==='accepted');
  const retry=accepted?.recall===accepted?.text?.length?accepted?.text:'';
  rows.push({...item,model,retry});
}
function failure(rows,model){
  const last=rows.findLast(x=>x.kind==='model_unavailable'||x.kind==='delta'||x.kind==='brief');
  return last?.kind==='model_unavailable'&&last.model===model?last:null;
}
function failedModel(node,item,current,disabled,dirty,choose,recover,request,id){
  const details=node.querySelector('details')?.open;
  node.replaceChildren();
  append(node,'strong','Модель недоступна. Задача не началась.');
  const info=append(node,'details','');
  info.open=!!details;
  append(info,'summary','Подробности');info.append(item.text);
  if(item.resolved)append(node,'p','Модель снова доступна. Запрос не отправлен.');
  if(current&&!item.resolved){
    const test=append(node,'button','Проверить снова');
    test.disabled=disabled;
    const message=append(node,'span','');
    message.setAttribute('role','status');
    test.onclick=async()=>{
      test.disabled=true;
      message.textContent='Проверяем…';
      try{
        const result=await request({id,check_model:true},undefined,'settings');
        if(!node.isConnected)return;
        if(result.ready)item.resolved=true;
        else message.textContent='Модель ещё недоступна.';
      }catch{message.textContent='Проверка недоступна. Откройте окно заново.'}
      finally{test.disabled=disabled}
    };
    const b=append(node,'button','Сменить модель');b.disabled=disabled;b.onclick=choose;
  }
  if(current){
    if(item.retry){
      const r=append(node,'button','Вернуть запрос');r.disabled=disabled||dirty;r.onclick=recover;
    }
  }
}
function waitTime(t){return new Date(t).toLocaleString(undefined,{month:'short',day:'numeric',hour:'2-digit',minute:'2-digit'})}
function fold(el,i){
  const key='bfg.nav.fold.'+i;
  const toggle=hide=>{
    el.setAttribute('aria-expanded',String(!hide));
    for(let n=el.nextElementSibling;n&&n.tagName!=='H3';n=n.nextElementSibling)n.hidden=hide;
  };
  let hide=matchMedia('(max-width: 700px)').matches&&i>1;
  try{hide=JSON.parse(localStorage.getItem(key))??hide}catch{}
  toggle(hide);
  el.tabIndex=0;
  el.setAttribute('role','button');
  el.onclick=()=>{toggle(hide=!hide);try{localStorage.setItem(key,JSON.stringify(hide))}catch{}};
  el.onkeydown=e=>{if(['Enter',' '].includes(e.key)){e.preventDefault();el.click()}};
}
function draftSettings(node,store,enabled,count,remote,toggle){
  node.disabled=!store;
  node.title='Отключение удалит сохранённые тексты этого агента из браузера';
  node.setAttribute('aria-pressed',String(enabled));
  node.textContent=count>=20?'Лимит 20 черновиков':enabled?remote?'Черновики · вкладка':'Черновики · устройство':'Черновики · без записи';
  node.onclick=toggle;
}
const draftWarning=lost=>lost?'Черновик не сохранён. Проверьте объём хранилища браузера.':'Прикрепите файлы заново перед отправкой.';
const snapshot = /^\/(projects?|skills|utilities|stats|network|cost( memory)?|inspect|evidence|progress|model|resources|journal|help|schedule( calendar| history| preview| status)?|memory (project|session|status|activity|outbox|queue))$/;
function result(node,item,current,request,load,feed){
  const ctrl=new AbortController();
  load('results').then(m=>{
    if(!ctrl.signal.aborted)m.card(node,JSON.parse(item.text),{current,request,load,feed,signal:ctrl.signal,item});
  }).catch(()=>node.textContent='Не удалось открыть сведения');
  return ()=>ctrl.abort();
}
window.projectNav={snapshot,result,offline,contextCard,sourceLinks,draftSettings,draftWarning,receipt,planInfo,failedModel,failure,fold,waitTime,draftStore,groups,tree,threads,component,starters,trainingSwitch,confirmCorrection,finishRequests,stopEvent,composerHistory,copyReply};
