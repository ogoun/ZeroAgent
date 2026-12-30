import {jobState} from './viewMode.js';
// Build only the current page. Names and tags are text, never markup.
window.operatorNodes=({body,el,controls,button,call,confirmation,open,ask,manage,rename,readOnly},nodes,now,query,upgrade,filtered)=>{
    if(!nodes.length)el(body,'p',query||filtered?'Нет совпадений. Проверьте поиск и фильтры.':'Подключите первый узел по SSH или создайте приглашение.','node-empty');
    const list=el(body,'ul','','node-list');
    const stamp=at=>new Date(at*1000).toLocaleString('ru-RU');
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
      if(connected)status.title=stamp(node.last_seen);
      if(connected){
        manage(node,line,main);
        const {inventory,tags}=node.details;
        const meta=el(main,'div','','node-meta');
        el(meta,'span',inventory.platform);
        if(tags.length)el(meta,'span',tags.join(' · '));
        const box=window.operatorReboot(card,node,el,readOnly?null:button,call);
        // Center in the dialog once the rest of the directory is laid out.
        if(box&&query===name)requestAnimationFrame(()=>requestAnimationFrame(()=>{
          const dialog=box.closest('dialog[open]');
          if(!dialog||!box.isConnected)return;
          const item=box.getBoundingClientRect();
          dialog.scrollTop+=item.top-dialog.getBoundingClientRect().top+(item.height-dialog.clientHeight)/2;
        }));
        const access=el(card,'div','','node-access');
        jobState(access,node,stamp);
        el(access,'span',node.enabled?'Проект подключён':node.assigned?'Доверие изменилось':node.trusted?'Без доступа проекта':'Для групп подтвердите доверие к папке');
        const available=[inventory.console==='read'?'Команды чтения':inventory.console&&'Консольные команды',inventory.service_paths&&'Каталоги служб',inventory.services&&'Проверка служб',inventory.packages&&(inventory.security_updates?'Обновления пакетов APT':'Проверка пакетов APT'),inventory.listeners&&'Слушающие TCP-порты',inventory.security_updates&&'Обновления безопасности',...Object.keys(inventory.recipes)].filter(Boolean);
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
      if(readOnly){
        if(connected)button(row,'Задания',()=>call({action:'tasks',name,binding}));
        continue;
      }
      if(connected){
        button(row,'В чат',()=>ask(name),true);
        button(row,'Задания',()=>call({action:'tasks',name,binding}));
        button(row,'Метки',()=>open(node));
        button(row,'Переименовать',()=>rename(node));
      }
      if(connected&&(node.trusted||node.assigned)){
        const enabled=!node.assigned;
        const label=enabled?'Дать доступ проекту':'Убрать доступ проекта';
        button(row,label,()=>confirmation(row,label+' · '+name+'? '+(enabled?node.automatic?'Проект сможет выполнять команды без подтверждений с правами Оператора.':'Проект увидит узел и метки. Для команд действует режим узла.':'Групповые расписания проекта будут отменены.'),{action:'assign',name,binding,enabled}));
      }
      button(row,'Отозвать',()=>confirmation(row,'Отозвать доступ для '+name+'?',{action:'revoke',name,binding})).className='revoke';
    }
 };
window.operatorJobName=(k,title,recipes)=>k.command?'Команда на узле':k.service_paths?'Каталоги служб'+' · '+k.service_paths:k.service?'Служба · '+k.service:k==='package_check'?'Проверка пакетов':k==='package_updates'?'Обновление пакетов':title[k]||recipes.find(([,id])=>id===k.recipe)?.[0]||'Сценарий';
