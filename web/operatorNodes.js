// Build only the current page. Names and tags are text, never markup.
window.operatorNodes=({body,el,controls,button,call,confirmation,open},nodes,now,query,upgrade)=>{
    if(!nodes.length)el(body,'p',query?'Нет совпадений. Проверьте имя узла.':'Подключите первый узел по SSH или создайте приглашение.','node-empty');
    const list=el(body,'ul','','node-list');
    for(const node of nodes){
      const name=node.name,binding=node.binding;
      const card=el(list,'li'),line=el(card,'div','','node-line');
      el(line,'i','','node-icon').setAttribute('aria-hidden','true');
      const main=el(line,'div','','node-title');
      el(main,'strong',name);
      const connected=node.last_seen!==null,seconds=now-node.last_seen;
      const live=connected&&seconds<45;
      const status=el(line,'span',node.expires?(node.expires<=now?'Истекло':'Ожидает подключения'):
        !connected?'Ожидает ответа':live?'На связи':seconds<60?'Ответ менее минуты назад':'Ответ '+Math.floor(seconds/60)+' мин назад',live?'node-state live':'node-state');
      if(connected)status.title=new Date(node.last_seen*1000).toLocaleString('ru-RU');
      if(connected){
        const {inventory,tags}=node.details;
        const meta=el(main,'div','','node-meta');
        el(meta,'span',inventory.platform);
        if(tags.length)el(meta,'span',tags.join(' · '));
        const access=el(card,'div','','node-access');
        el(access,'span',node.enabled?'Проект подключён':node.assigned?'Доверие изменилось':node.trusted?'Без доступа проекта':'Для групп подтвердите доверие к папке');
        const available=[inventory.services&&'Проверка служб',inventory.packages&&(inventory.security_updates?'Обновления пакетов APT':'Проверка пакетов APT'),inventory.listeners&&'Слушающие TCP-порты',inventory.security_updates&&'Обновления безопасности',...Object.keys(inventory.recipes)].filter(Boolean);
        el(access,'span',available.join(' · ')||'Разрешён только просмотр сведений');
        if(inventory.version){
          const {version,self_update,update_failed}=inventory;
          el(meta,'span','bfg '+version.join('.'));
          const newer=upgrade(version);
          el(access,'span',self_update?'Автообновление':'Ручное обновление');
          if(newer)el(access,'span',update_failed?'Ошибка обновления. Повтор через минуту.':(self_update?'Обновление при простое':'Доступно обновление')+' · '+newer);
        }else if(inventory.platform!=='other')el(access,'span','Один раз обновите bfg на узле и перезапустите службу.');
      }
      const row=controls(card);
      if(connected){
        button(row,'Задания',()=>call({action:'tasks',name,binding}));
        button(row,'Метки',()=>open(node));
      }
      if(node.last_seen!==null&&(node.trusted||node.assigned)){
        const enabled=!node.assigned;
        const label=enabled?'Дать доступ проекту':'Убрать доступ проекта';
        button(row,label,()=>confirmation(row,label+' · '+name+'? '+(enabled?'Проект увидит имена, ОС, метки и доступные действия. Проверки выполняются сразу. Для изменений и расписаний потребуется подтверждение.':'Групповые расписания проекта будут отменены.'),{action:'assign',name,binding,enabled}));
      }
      button(row,'Отозвать',()=>confirmation(row,'Отозвать доступ для '+name+'?',{action:'revoke',name,binding})).className='revoke';
    }
 };
window.operatorJobName=(k,title,recipes)=>k.service?'Служба · '+k.service:k==='package_check'?'Проверка пакетов':k==='package_updates'?'Обновление пакетов':title[k]||recipes.find(([,id])=>id===k.recipe)?.[0]||'Сценарий';
window.operatorServiceState=s=>({running:'Запущена',stopped:'Остановлена',paused:'Приостановлена',missing:'Отсутствует',failed:'Ошибка',transitioning:'Меняет состояние'})[s];
window.operatorUpgrade=({controls,button,confirmation},body,name,binding,info,active,schedules)=>{
  if(!info.packages||!info.security_updates||active?.kind==='package_updates'||schedules.some(s=>s.kind==='package_updates'))return;
  const row=controls(body);
  button(row,'Обновить пакеты APT',()=>confirmation(row,name+' · '+'Обновить индексы APT и установленные пакеты один раз? Службы могут перезапуститься. Без удаления пакетов и перезагрузки узла.',{action:'schedule',name,binding,kind:'package_updates',frequency:'once'}));
};
