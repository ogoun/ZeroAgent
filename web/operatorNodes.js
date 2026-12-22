// Build only the current page. Names and tags are text, never markup.
window.operatorNodes=({body,el,controls,button,call,confirmation,open},nodes,now,query)=>{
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
        const available=[inventory.listeners&&'Слушающие TCP-порты',inventory.security_updates&&'Обновления безопасности',...Object.keys(inventory.recipes)].filter(Boolean);
        el(access,'span',available.join(' · ')||'Разрешён только просмотр сведений');
      }
      const row=controls(card);
      if(connected){
        button(row,'Задания',()=>call({action:'tasks',name,binding}));
        button(row,'Метки',()=>open(node));
      }
      if(node.last_seen!==null&&(node.trusted||node.assigned)){
        const enabled=!node.assigned;
        const label=enabled?'Дать доступ проекту':'Убрать доступ проекта';
        button(row,label,()=>confirmation(row,label+' · '+name+'? '+(enabled?'Проект увидит имя, ОС, метки и сценарии для групповых задач. Разрешения на установку обновлений и запуск сценариев настраиваются отдельно на узле. Действия требуют подтверждения.':'Групповые расписания проекта будут отменены.'),{action:'assign',name,binding,enabled}));
      }
      button(row,'Отозвать',()=>confirmation(row,'Отозвать доступ для '+name+'?',{action:'revoke',name,binding})).className='revoke';
    }
 };
