// The ticket lives only in this dialog. No chat messages, storage or URL parameters.
window.operators=async(parent,id,request,el,load)=>{
  if(parent&&!parent.open||document.querySelector('.operators'))return;
  load('operatorAlerts').then(show=>show(request)).catch(()=>{});
  const abort=new AbortController();
  const d=el(document.body,'dialog','','palette prefs operators');
  d.setAttribute('aria-label','Узлы');
  d.onkeydown=e=>e.stopPropagation();
  let secret='',timer,busy=false;
  d.onclose=()=>{abort.abort();secret='';clearTimeout(timer);d.remove()};
  const top=el(d,'header');
  el(top,'h2','Узлы');
  const button=(row,label,fn,primary=false)=>{
    const b=el(row,'button',label,primary?'primary':'');
    b.onclick=fn;return b;
  };
  button(top,'×',()=>d.close()).setAttribute('aria-label','Закрыть узлы');
  el(d,'p','Оператор сам подключается к этому серверу bfg.');
  const alert=el(d,'p');
  alert.setAttribute('role','alert');
  const body=el(d,'article','','prefs-list');
  body.style.overflowWrap='anywhere';
  const controls=box=>{
    const row=el(box,'div','','prefs-actions');
    row.style.alignItems='center';
    return row;
  };
  const field=(title,value,placeholder)=>{
    const label=el(body,'label',title);
    const input=el(label,'input');
    input.value=value;input.placeholder=placeholder;input.autocomplete='off';input.spellcheck=false;
    return input;
  };
  const confirmation=(row,question,op)=>{
    row.replaceChildren();
    el(row,'strong',question);
    const cancel=button(row,'Отмена',()=>call());
    button(row,'Подтвердить',()=>call(op));
    cancel.focus();
  };
  const tasks=(name,binding,{schedules,active,history,baseline,added,removed})=>{
    body.replaceChildren();
    alert.textContent='';
    const title={listeners:'Слушающие TCP-порты',security_updates:'Обновления безопасности Windows'};
    const frequency={once:'Один раз',daily:'Раз в сутки',weekly:'Раз в неделю'};
    const date=at=>new Date(at*1000).toLocaleString('ru-RU');
    const bar=controls(body);
    button(bar,'← Узлы',()=>call());
    el(bar,'strong',name);
    button(bar,'Обновить',()=>call({action:'tasks',name,binding}));
    if(active)el(body,'p','Выдано задание №'+active.id+' · '+title[active.kind]+'. Отмена расписания остановит только будущие запуски.');
    for(const kind of Object.keys(title)){
      const label=el(body,'strong',title[kind]);
      const ports=kind==='listeners';
      const plan=schedules.find(s=>s.kind===kind);
      el(body,'p',ports?'На самом узле с --allow-listeners.':
        'Нужны --allow-security-updates и права администратора. Без перезагрузки.');
      if(plan){
        el(body,'p',frequency[plan.frequency]+' · '+date(plan.due));
        const row=controls(body);
        button(row,'Отменить расписание',()=>confirmation(row,'Снять «'+title[kind]+'»?',{action:'cancel',name,binding,kind}));
      }else if(active?.kind!==kind){
        const row=controls(body),period=el(row,'select');
        period.setAttribute('aria-label','Период · '+label.textContent);
        for(const [key,value] of Object.entries(frequency))el(period,'option',value).value=key;
        button(row,ports?'Проверять порты':'Устанавливать обновления',()=>{
          const value=period.value;
          confirmation(row,name+' · '+(ports?'Проверить порты':'Установить обновления безопасности')+' при следующем подключении. '+frequency[value]+'?',{action:'schedule',name,binding,kind,frequency:value});
        });
      }
    }
    if(!history.length)return;
    const changes=added.length||removed.length;
    if(changes){
      const warning=el(body,'p','Изменения TCP. '+(added.length?'Добавлены '+added.join(', ')+'. ':'')+(removed.length?'Исчезли '+removed.join(', '):''));
      warning.setAttribute('role','alert');warning.style.color='var(--warning)';
    }
    const last=history.findLast(r=>r.job.kind==='listeners');
    el(body,'strong','Последние результаты');
    const errors={denied:'Нет разрешения на узле',failed:'Ошибка выполнения',unsupported:'Система не поддерживается',interrupted:'Выполнение прервано. Проверьте узел перед повтором',expired:'Срок истёк. Результат неизвестен'};
    for(const row of history.reverse()){
      const {job,at,report}=row;
      el(body,'p','№'+job.id+' · '+title[job.kind]+' · '+date(at));
      const update=report.updated;
      if(update)el(body,'strong','Установлено '+update.installed+', осталось '+update.remaining+(update.reboot?'. Требуется перезагрузка':''));
      else if(report.ports){
        el(body,'strong','TCP · '+(report.ports.tcp.join(', ')||'нет портов'));
        if(row===last){
          if(!baseline||changes){
            const nav=controls(body);
            button(nav,'Принять за образец',()=>confirmation(nav,'Сравнивать с результатом №'+job.id+'?',{action:'baseline',name,binding,id:job.id}));
          }else el(body,'p','Совпадает с образцом');
        }
      }else el(body,'strong',errors[report]||'Проверьте узел');
    }
  };
  const display=({listen,nodes,now,invitation},address)=>{
    body.replaceChildren();
    alert.textContent='';
    if(invitation){
      secret=invitation;
      clearTimeout(timer);
      timer=setTimeout(()=>{secret='';if(d.open)call()},600000);
    }
    if(listen){
      el(body,'strong','Приём включён · '+listen);
      const row=controls(body);
      button(row,'Остановить приём',()=>confirmation(row,'Отключить узлы до следующего запуска приёма?',{action:'stop',listen}));
    }else{
      const input=field('Адрес и порт агента',address||'127.0.0.1:7744','IP:порт');
      el(body,'p','Для другого узла замените 127.0.0.1 на доступный ему IP агента.');
      const row=controls(body);
      button(row,'Включить приём',()=>{
        const listen=input.value.trim();
        if(!listen)return input.focus();
        confirmation(row,'Слушать '+listen+'?',{action:'start',listen});
      },true);
    }
    if(secret){
      el(body,'strong','Приглашение для одного узла');
      el(body,'p','Скачайте до закрытия окна. Срок 10 минут. Передайте файл защищённо. После подключения удалите обе копии.');
      const row=controls(body);
      const save=button(row,'Скачать приглашение',()=>{
        const url=URL.createObjectURL(new Blob([secret],{type:'text/plain'}));
        const a=document.createElement('a');
        a.href=url;a.download='bfg.invite';a.click();
        setTimeout(()=>URL.revokeObjectURL(url),2000);
      },true);
      button(row,'Готово',()=>{secret='';clearTimeout(timer);call()});
      save.focus();
    }else{
      const name=field('Имя нового узла','','Например, office-1');
      name.maxLength=48;
      const invite=()=>{
        if(!/^[a-zA-Z0-9_-]{1,48}$/.test(name.value)){
          alert.textContent='Используйте латинские буквы, цифры, дефис или подчёркивание.';
          name.focus();return;
        }
        call({action:'invite',name:name.value});
      };
      name.onkeydown=e=>{if(e.key==='Enter'){e.preventDefault();invite()}};
      const nav=controls(body);
      button(nav,'Создать приглашение',invite,true);
      if(listen)button(nav,'Установить по SSH',async()=>{
        const open=await load('operatorInstall');
        if(d.open)open(d,id,request,el,listen,name.value,call);
      });
    }
    const help=el(body,'details');
    help.open=!!secret;
    el(help,'summary','Как подключить Оператор вручную');
    el(help,'p','На узле с bfg в папке с приглашением укажите адрес агента.');
    for(const [title,cmd] of [
      ['PowerShell','Get-Content -Raw -LiteralPath bfg.invite | bfg operator join --agent IP:порт'],
      ['Linux','bfg operator join --agent IP:порт < bfg.invite'],
      ['Запуск Оператора','bfg operator run']
    ]){
      el(help,'p',title);el(help,'code',cmd);
    }
    const bar=controls(body);
    el(bar,'strong','Узлы · '+nodes.length);
    button(bar,'Обновить',()=>call());
    for(const node of nodes){
      const row=controls(body),name=node.name,binding=node.binding;
      el(row,'strong',name);
      const seconds=now-node.last_seen;
      el(row,'small',node.expires?(node.expires<=now?'Истекло':'Ожидает подключения'):
        node.last_seen===null?'Ожидает ответа':seconds<45?'На связи':seconds<60?'Ответ менее минуты назад':'Ответ '+Math.floor(seconds/60)+' мин назад').style.marginRight='auto';
      if(node.last_seen!==null)button(row,'Задания',()=>call({action:'tasks',name,binding}));
      if(node.last_seen!==null&&(node.trusted||node.assigned)){
        const enabled=!node.assigned;
        const label=enabled?'Дать доступ проекту':'Убрать доступ проекта';
        button(row,label,()=>confirmation(row,label+' · '+name+'? '+(enabled?'Агент увидит имя. Действия по подтверждению.':'Расписания сохранятся.'),{action:'assign',name,binding,enabled}));
        if(!enabled&&!node.enabled)el(row,'small','Доверие изменилось');
      }
      button(row,'Отозвать',()=>confirmation(row,'Отозвать доступ для '+name+'?',{action:'revoke',name,binding}));
    }
  };
  async function call(op={action:'list'}){
    if(busy)return;
    busy=true;body.inert=true;
    try{
      const data=await request({id,op},abort.signal,'operators');
      if(!d.open)return;
      if(data.error){alert.textContent=data.error;return;}
      window.operatorAlerts?.(request);
      if(op.action==='revoke'){secret='';clearTimeout(timer)}
      body.inert=false;
      if(data.history)tasks(op.name,op.binding,data);else display(data,op.listen);
    }catch{alert.textContent='Проверьте адрес и порт. Если сеанс изменился, откройте настройки заново.'}
    finally{busy=false;body.inert=false}
  }
  d.showModal();
  await call();
};
