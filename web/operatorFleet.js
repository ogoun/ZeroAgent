// The same selector, authorization checks and batch receipts serve chat and the UI.
window.operatorFleet=({body,alert,controls,button,call,field,el,request,id,signal,groups={},group},mode)=>{
  body.replaceChildren(); alert.textContent='';
  const bar=controls(body);
  const back=button(bar,'← Узлы',()=>call());
  back.focus();
  if(mode==='help'){
    const help=el(body,'details');
    help.open=true;
    el(help,'summary','Как подключить Оператор вручную');
    el(help,'p','На узле с bfg в папке с приглашением укажите адрес агента.');
    for(const [title,cmd] of [
      ['PowerShell','Get-Content -Raw -LiteralPath bfg.invite | bfg operator join --agent IP:порт'],
      ['Linux','bfg operator join --agent IP:порт < bfg.invite'],
      ['Запуск Оператора','bfg operator run']
    ]){
      el(help,'p',title);el(help,'code',cmd);
    }
    return;
  }
  const split=s=>s.trim().split(/[,\s]+/).filter(Boolean);
  if(mode){
    const {name,binding,details}=mode;
    el(bar,'strong',name);
    const tags=field('Метки через запятую',details.tags.join(', '),'office, web');
    el(body,'p','До 32 меток. Используйте латинские буквы, цифры, дефис или подчёркивание.');
    button(controls(body),'Сохранить',()=>call({action:'tags',name,binding,tags:split(tags.value)}),true);
    tags.focus();return;
  }
  el(bar,'strong','Групповое задание');
  el(body,'p','Только узлы с доступом для текущего проекта. Все фильтры применяются вместе.');
  const select=(title,choices)=>{
    const input=el(el(body,'label',title),'select');
    for(const [key,text] of Object.entries(choices))el(input,'option',text).value=key;
    return input;
  };
  const names=field('Имена через запятую или * для всех','*','office-1, office-2');
  const os=select('Операционная система',{'':'Все системы',linux:'Linux',debian:'Debian',ubuntu:'Ubuntu',windows:'Windows'});
  const filter=select('Группа',{'':'Все группы'});
  for(const name of Object.keys(groups))el(filter,'option',name).value=name;
  filter.value=group||'';
  const tags=field('Все указанные метки','','office, web');
  const action=select('Действие',{inventory:'Доступные действия',report:'Результаты',listeners_once:'Проверить порты',
    listeners_weekly:'Проверять порты еженедельно',security_updates_once:'Установить обновления безопасности',
    packages_update_once:'Обновить пакеты APT',security_updates_daily:'Обновления безопасности ежедневно',recipe_once:'Сценарий один раз',
    recipe_daily:'Сценарий ежедневно',recipe_weekly:'Сценарий еженедельно',cancel_batch:'Отменить будущие запуски'});
  const recipe=field('Имя локального сценария','','verify');
  const batch=field('Номер группы заданий','','');
  batch.inputMode='numeric';
  const actions=controls(body);
  const output=el(body,'section');
  output.setAttribute('aria-live','polite');
  const read=()=>['inventory','report'].includes(action.value);
  const send=button(actions,'Показать',()=>submit(),true);
  const statuses={issued:'Выдано',idle:'Нет заданий',queued:'В очереди',completed:'Выполнено',failed:'Ошибка',unknown:'Неизвестно',unsupported:'Не поддерживается',denied:'Нет разрешения'};
  const reset=()=>{
    recipe.parentElement.hidden=!action.value.startsWith('recipe_');
    batch.parentElement.hidden=!['report','cancel_batch'].includes(action.value);
    send.textContent=read()?'Показать':action.value==='listeners_once'?'Проверить порты':'Проверить состав';
    output.replaceChildren();alert.textContent='';
  };
  for(const control of [names,os,filter,tags,action,recipe,batch])control.oninput=reset;
  reset();
  async function submit(offset=0,proof){
    const args={node:names.value.trim(),action:action.value,tags:split(tags.value),offset};
    if(os.value)args.os=os.value;
    if(filter.value)args.group=filter.value;
    if(!recipe.parentElement.hidden)args.recipe=recipe.value.trim();
    if(!batch.parentElement.hidden&&batch.value)args.batch=Number(batch.value);
    if(!args.node)return names.focus();
    if(args.recipe==='')return recipe.focus();
    if(args.action==='cancel_batch'&&!args.batch)return batch.focus();
    body.inert=true;output.replaceChildren();alert.textContent='';
    try{
      const data=await request({id,op:{action:'fleet',args,proof}},signal,'operators');
      if(!body.isConnected)return;
      body.inert=false;
      if(data.error)throw Error();
      const title=el(output,'strong',action.selectedOptions[0].textContent);
      title.tabIndex=-1;
      if(data.proof){
        if(args.action==='packages_update_once')el(output,'p','Обновить индексы APT и установленные пакеты один раз? Службы могут перезапуститься. Без удаления пакетов и перезагрузки узла.');
        title.textContent+=' · '+data.nodes.length;
        const offline=data.nodes.filter(n=>!n.online).length;
        if(offline)el(output,'p','Нет свежей связи · '+offline+'. Задание будет ждать подключения.');
        if(data.blocked)el(output,'p','Недоступно на узлах · '+data.blocked+'. Уточните фильтр или разрешения.');
        const names=el(output,'details');
        names.open=data.nodes.length<=30;
        el(names,'summary','Состав группы · '+data.nodes.length);
        for(const n of data.nodes)el(names,'p',[n.name,n.platform,!n.online&&'Нет связи',!n.enabled&&statuses.denied].filter(Boolean).join(' · '));
        const row=controls(output);
        const cancel=button(row,'Отмена',reset);
        if(!data.blocked)button(row,'Подтвердить',()=>submit(0,data.proof),true);
        cancel.focus({preventScroll:true});
      }else if(data.state==='queued'){
        title.textContent+=' · '+statuses.queued+' · '+data.count+' · №'+data.batch;
        batch.value=data.batch;
        button(controls(output),'Результаты',()=>{action.value='report';reset();submit()});
        title.focus();
      }else if(data.cancelled_schedules!=null){
        title.textContent+=' · '+data.cancelled_schedules;title.focus();
      }else{
        title.textContent+=' · '+data.total;
        el(output,'p',Object.entries(data.counts).map(([k,v])=>statuses[k]+' '+v).join(' · '));
        for(const n of data.nodes){
          const row=el(output,'details');
          el(row,'summary',[n.name,n.os,statuses[n.state],...(n.recipes||[])].join(' · '));
          const line=(...parts)=>el(row,'p',parts.join(' · '));
          if(n.tags.length)line('Метки',...n.tags);
          line('Последняя связь',new Date(n.seen*1000).toLocaleString('ru-RU'));
          if(n.recipes){
            if(n.security_updates)line('Обновления безопасности');
            if(n.service_paths)line('Каталоги служб');
            if(n.services)line('Проверка служб');
            if(n.packages_check)line(n.packages_update_once?'Обновления пакетов APT':'Проверка пакетов APT');
            if(n.listeners)line('Слушающие TCP-порты');
            if(!n.recipes.length&&!n.security_updates&&!n.listeners&&!n.packages_check&&!n.services)line(statuses.denied);
          }
          const title=k=>k.recipe||window.operatorJobName(k,{listeners:'Слушающие TCP-порты',security_updates:'Обновления безопасности'},[]);
          for(const j of [n.active,n.scheduled,n.last?.job].filter(Boolean)){
            line(title(j.kind),j.batch?'№'+j.batch:'',j.due?new Date(j.due*1000).toLocaleString('ru-RU'):'#'+j.id);
          }
          const r=n.last?.report;
          if(n.last)line(new Date(n.last.at*1000).toLocaleString('ru-RU'));
          if(r?.service_paths)window.operatorPaths(r.service_paths,line);
          if(r?.service)line(window.operatorServiceState(r.service));
          if(r?.packages)line('Доступно обновлений · ',r.packages.available);
          if(r?.ports)line('TCP',...r.ports.tcp);
          if(r?.exit)line('Код завершения',r.exit.code);
          if(r?.updated)line('Установлено',r.updated.installed,'Осталось',r.updated.remaining,r.updated.reboot?'При установке требовалась перезагрузка':'');
        }
        if(data.next_offset!=null)button(controls(output),'Далее',()=>submit(data.next_offset));
        title.focus();
      }
      title.scrollIntoView({block:'nearest'});
    }catch{alert.textContent='Проверьте доступ проекта, состав группы и действующие задания. Обновите список.'}
    finally{body.inert=false}
  }
};
window.operatorUpgrade=({controls,button,confirmation},body,name,binding,info,active,schedules)=>{
  if(!info.packages||!info.security_updates||active?.kind==='package_updates'||schedules.some(s=>s.kind==='package_updates'))return;
  const row=controls(body);
  button(row,'Обновить пакеты APT',()=>confirmation(row,name+' · '+'Обновить индексы APT и установленные пакеты один раз? Службы могут перезапуститься. Без удаления пакетов и перезагрузки узла.',{action:'schedule',name,binding,kind:'package_updates',frequency:'once'}));
};
window.operatorPaths=({units,partial},line)=>{
  for (const {unit,directories} of units){
    line(unit);
    for(const [key,path] of Object.entries(directories))line(key+' · '+path);
  }
  if(partial)line('Часть путей недоступна');
  else if(!units.length)line('Службы не найдены');
};
