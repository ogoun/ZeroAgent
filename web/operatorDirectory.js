import {nodeAddress} from './viewMode.js';
// Selection spans pages, but never survives a change of enrollment or policy.
window.operatorDirectory=({state,data,body,alert,controls,button,call,field,el,query})=>{
  const {selected,view}=state;
  const {groups={},revision,total,all=total,online,offset,limit,nodes}=data;
  if(state.revision!==revision)selected.clear();
  state.revision=revision;
  const groupNames=Object.keys(groups).sort((a,b)=>a.localeCompare(b));
  const matches=data.matches||nodes.filter(n=>n.last_seen!==null).map(n=>n.name);
  const automatic='Без подтверждений',confirm='С подтверждением',inherit='Наследовать';
  const refresh=(skip=0,q=query)=>call({action:'list'},q,skip);
  const select=(box,label,items,value)=>{
    const input=el(box,'select');
    input.setAttribute('aria-label',label);
    for(const [key,text] of items)el(input,'option',text).value=key;
    if(value!=null)input.value=value;
    return input;
  };
  const modes=[['confirm',confirm],['auto',automatic]];
  const options=groupNames.map(g=>[g,g]);
  const checkboxes=new Map();
  const heading=(box,title)=>{
    const h=el(box,'h2',title);
    h.tabIndex=-1;h.focus();
  };
  const subpage=title=>{
    body.replaceChildren();alert.textContent='';
    const bar=controls(body);
    button(bar,'← Узлы',()=>refresh(offset));
    const box=el(body,'section','','directory-editor');
    heading(box,title);
    body.closest('dialog').scrollTop=0;
    return box;
  };
  const rename=({name,binding,address})=>{
    const box=subpage('Переименовать узел');
    el(box,'strong',[name,address].filter(Boolean).join(' · '));
    el(box,'p','Имя изменится в Операторе и в новых запросах. Имя компьютера, права и расписания сохранятся.');
    const input=field('Новое имя узла',name,'office-1',box);
    input.maxLength=48;
    el(box,'small','Используйте латинские буквы, цифры, дефис или подчёркивание.');
    const issue=el(box,'p');
    issue.setAttribute('role','alert');
    const row=controls(box);
    button(row,'Отмена',()=>refresh(offset));
    const submit=async()=>{
      const new_name=input.value.trim();
      if(new_name===name)return refresh(offset);
      if(!/^[a-zA-Z0-9_-]{1,48}$/.test(new_name)){
        issue.textContent='Имя узла может содержать латинские буквы, цифры, дефис и подчёркивание.';
        input.focus();return;
      }
      const error=await call({action:'rename',name,binding,new_name},query||total>limit?new_name:'',0);
      if(!error||!box.isConnected)return;
      issue.textContent=error==='name'?'Имя занято другим узлом или совпадает с его меткой.':
        error==='busy'?'Дождитесь завершения задания на узле и повторите попытку.':
        error==='changed'?'Узел изменился. Вернитесь к списку и выберите узел заново.':
        'Не удалось сохранить имя узла.';
      input.focus();
    };
    button(row,'Сохранить',submit,true);
    input.onkeydown=e=>{if(e.key==='Enter'&&!e.isComposing){e.preventDefault();submit()}};
    input.oninput=()=>{issue.textContent=''};
    input.focus();input.select();
  };
  const protection=(names,enabled,available=true)=>{
    const box=subpage('Защита обслуживания');
    el(box,'strong',names.slice(0,8).join(', ')+(names.length>8?' …':''));
    el(box,'p',enabled?'Только встроенные проверки и планы с возвратом. Завершите задания и отмените расписания изменений.':'Снова разрешить команды без плана возврата?');
    if(enabled&&!available)el(box,'p','До обновления доступны только проверки.');
    el(box,'p','Проверьте копию и план. Оператор сверяет коды выхода.');
    button(box,enabled?'Включить защиту':'Отключить защиту',()=>call({action:'manage',revision,edit:{kind:'protect',names,enabled}}));
  };
  const edit=(kind,names=[],group,personal,individual=false)=>{
    const updating=kind==='update',creating=kind==='create',setting=kind==='override';
    const box=subpage(updating?'Настройки группы':creating?'Создать группу':setting?'Режим работы узлов':'Переместить в группу');
    const info=updating?groups[group]:null;
    el(box,'p',info?group+' · '+info.count:names.length+' · '+names.slice(0,8).join(', ')+(names.length>8?' …':''));
    let input,mode;
    if(creating||updating){
      input=field('Название группы',group||'','Например, Тестовые',box);
      input.maxLength=48;
      el(box,'small','Буквы, цифры, пробел, дефис и подчёркивание.');
    }
    const label=el(box,'label',setting?'Режим узла':kind==='move'?'Группа':'Режим группы');
    if(kind==='move'){
      input=select(label,'Группа',[['','Без группы'],...options],group);
    }else{
      mode=select(label,setting?'Режим узла':'Режим группы',setting?[['inherit',inherit],...modes]:modes,
        setting?personal==null?'inherit':personal?'auto':'confirm':info?.auto?'auto':'confirm');
    }
    el(box,'p',setting?'Если выбрать наследование, действует режим группы. Вне группы потребуется подтверждение.':
      'У узла одна группа. Индивидуальный режим имеет приоритет. Пустая группа исчезнет автоматически.');
    if(info?.overrides)el(box,'p','Индивидуальные настройки сохранятся · '+info.overrides);
    if(individual)el(box,'p',group?group+' · '+(groups[group]?.auto?automatic:confirm):'Без группы');
    const warning=el(box,'div','','directory-warning');
    const row=controls(box);
    const preview=()=>{
      row.replaceChildren();
      const danger=mode?.value==='auto'||kind==='move'&&groups[input.value]?.auto||setting&&mode.value==='inherit'&&(individual?groups[group]?.auto:groupNames.some(g=>groups[g].auto));
      warning.hidden=!danger;
      warning.textContent='Без подтверждений агент сможет менять файлы, запускать команды и создавать расписания с правами Оператора. Режим действует для прямых запросов и всех подключённых проектов.';
      button(row,'Отмена',()=>refresh(offset));
      button(row,'Сохранить',()=>{
        const name=input?.value.trim();
        if((creating||updating)&&!name)return input.focus();
        const change=setting?{kind,names,mode:mode.value}:kind==='move'?{kind,names,group:name||null}:
          updating?{kind,group,name,mode:mode.value}:{kind,names,group:name,mode:mode.value};
        call({action:'manage',revision,edit:change});
      },true);
      if(updating)button(row,'Расформировать',()=>{
        row.replaceChildren();
        el(row,'strong','Убрать группу? Узлы останутся подключёнными. Для наследуемого режима снова потребуется подтверждение.');
        button(row,'Отмена',preview);
        button(row,'Расформировать',()=>call({action:'manage',revision,edit:{kind:'disband',group}}));
      }).className='revoke';
    };
    if(mode)mode.onchange=preview;
    if(input)input.oninput=preview;
    preview();
  };
  const groupList=()=>{
    const box=subpage('Группы');
    if(!data.read_only)el(box,'p','Для новой группы отметьте узлы в списке и нажмите «Создать группу».');
    for(const g of groupNames){
      const row=controls(box),info=groups[g];
      row.classList.add('directory-group');
      el(row,'strong',g+' · '+info.count);
      el(row,'span',info.auto?automatic:confirm);
      button(row,'Показать узлы',()=>{state.view={group:g};refresh(0,'')});
      if(!data.read_only)button(row,'Настройки группы',()=>edit('update',[],g));
    }
  };
  const bar=controls(body);
  bar.classList.add('node-search');
  const search=field('',query,'Имя, IP, метка или группа',bar);
  search.setAttribute('aria-label','Поиск по имени узла, IP, метке или группе');
  search.type='search';search.maxLength=96;
  const find=()=>call({action:'list'},search.value.trim(),0,true);
  search.onkeydown=e=>{
    if(e.key==='Escape'){e.preventDefault();body.closest('dialog').close()}
    if(e.key==='Enter'){e.preventDefault();find()}
  };
  search.onsearch=()=>{if(!search.value&&query)refresh(0,'')};
  button(bar,'Найти',find);
  button(bar,'Обновить',()=>refresh(offset));
  button(bar,'Группы'+' · '+groupNames.length,groupList);
  const filters=el(body,'div','','directory-filters');
  const filter=(key,title,values)=>{
    const input=select(filters,title,[['*',title],...values],view[key]??'*');
    input.onchange=()=>{
      if(input.value==='*')delete view[key];else view[key]=input.value;
      refresh(0,search.value.trim());
    };
  };
  filter('status','Все состояния',[['online','На связи'],['offline','Нет связи'],['pending','Ожидают подключения']]);
  filter('os','Все системы',[['linux','Linux'],['debian','Debian'],['ubuntu','Ubuntu'],['windows','Windows'],['other','Другие'],['unknown','Неизвестно']]);
  filter('group','Все группы',[['','Без группы'],...options]);
  filter('mode','Все режимы',[...modes,['inherit','По умолчанию']]);
  const order=select(filters,'Сортировка',[['name','По имени'],['attention','Важные сверху'],['address','По IP-адресу'],['seen','По последней связи'],['os','По системе'],['group','По группе'],['mode','По режиму']],view.sort);
  order.onchange=()=>{view.sort=order.value;view.desc=view.sort==='seen';refresh(0,search.value.trim())};
  const direction=button(filters,view.desc?'↓':'↑',()=>{view.desc=!view.desc;refresh(0,search.value.trim())});
  direction.setAttribute('aria-label',view.desc?'По убыванию':'По возрастанию');
  if(query||Object.keys(view).length)button(bar,'Сбросить',()=>{state.view={};refresh(0,'')});
  const nav=controls(body);
  nav.classList.add('node-count');
  el(nav,'strong','Узлы · '+(total>limit?(offset+1)+'–'+(offset+nodes.length)+' / ':'')+total).setAttribute('role','status');
  if(all&&online!=null)el(nav,'small','На связи'+' '+online+' / '+all);
  if(!data.read_only&&view.group&&Object.hasOwn(groups,view.group))button(nav,'Настройки группы',()=>edit('update',[],view.group));
  if(offset)button(nav,'Назад',()=>refresh(offset-limit));
  if(offset+nodes.length<total)button(nav,'Далее',()=>refresh(offset+limit));
  const batch=controls(body);
  batch.classList.add('directory-select');
  const draw=()=>{
    if(data.read_only){batch.remove();return}
    batch.replaceChildren();
    for(const [name,input] of checkboxes)input.checked=selected.has(name);
    if(matches.some(n=>!selected.has(n)))button(batch,'Выбрать все'+' · '+matches.length,()=>{for(const n of matches)selected.add(n);draw()});
    if(!selected.size)return;
    const names=[...selected];
    button(batch,'Снять выбор'+' · '+selected.size,()=>{selected.clear();draw()});
    button(batch,'Создать группу',()=>edit('create',names));
    if(options.length)button(batch,'Переместить в группу',()=>edit('move',names));
    button(batch,'Режим работы узлов',()=>edit('override',names));
    button(batch,'Защита обслуживания',()=>protection(names,true));
  };
  draw();
  const manage=(node,line,main)=>{
    const {name,automatic:auto}=node;
    nodeAddress(main,node);
    const {group,node_auto,protected:guarded}=node.details.management||{};
    const {console,maintenance}=node.details.inventory||{};
    if(!data.read_only){
      const input=el(line,'input','','directory-check');
      line.firstChild.replaceWith(input);
      input.type='checkbox';input.checked=selected.has(name);
      input.setAttribute('aria-label','Выбрать узел'+' '+name);
      input.onchange=()=>{if(input.checked)selected.add(name);else selected.delete(name);draw()};
      checkboxes.set(name,input);
    }
    const text=auto?automatic:confirm;
    const mode=data.read_only?el(main,'span',text):button(main,text,()=>edit('override',[name],group,node_auto,true));
    mode.className='directory-mode'+(auto?' auto':'');
    if(node.recovery_unverified)el(main,'strong','срочно проверьте восстановление сервиса','directory-warning');
    const guard=data.read_only?el(main,'span',guarded?'Защита включена':'Защита выключена'):button(main,guarded?'Защита включена':'Защита обслуживания',()=>protection([name],!guarded,!!maintenance));
    guard.className='directory-mode';
    if(!maintenance&&console==='confirm')el(main,'small','Для отката обновите Оператор на узле.');
    if(group)el(main,'small',' · '+group);
    if(node_auto!=null)el(main,'small',' · '+'Индивидуально');
  };
  return {search,nav,manage,rename};
};
