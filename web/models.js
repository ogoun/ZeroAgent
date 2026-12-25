import {el} from './viewMode.js';
// Profile metadata is session-bound. Selection goes through the normal prompt ID.
window.models=async(id,request,send,act,loadModule)=>{
  const load=opts=>request({id,...opts},undefined,'settings');
  const data=await load({connections:true});
  if(document.querySelector('dialog[open]'))return;

  const d=el(document.body,'dialog','','palette prefs');
  d.onclose=()=>d.remove();
  d.setAttribute('aria-label','Выбор модели');
  const top=el(d,'header');
  el(top,'h2','Выбор модели');
  const close=el(top,'button','×');
  close.setAttribute('aria-label','Закрыть выбор модели');
  close.onclick=()=>d.close();
  el(d,'p','По умолчанию — новый контекст. Перенос истории требует вашего согласия.');
  const cloud=!data.general&&data.rows.some(r=>r.active&&!r.local);
  if(cloud){
    el(d,'strong','Разделение работы');
    el(d,'p',data.rows.some(r=>r.helper)?
      'Анализ файлов, наблюдение и второй читатель /team на этом ПК. Итоги доступны облаку. Выбор сохраняется для проекта.':
      'Подключите локальную llama.cpp без ключа на этом ПК.');
  }
  if(!data.rows.length)el(d,'p','Нет доступных подключений.');
  for(const row of data.rows.sort((a,b)=>Number(b.active)-Number(a.active))){
    const box=el(d,'article');
    el(box,'strong',row.id);
    const desc=[row.local?'Локальное':'Облачное',row.backend];
    if(row.context)desc.push('контекст '+row.context+' токенов');
    if(row.parallel)desc.push('параллельных запросов до '+row.parallel);
    if(row.budget!=null)desc.push('лимит '+row.budget+' USD в день');
    if(row.price)desc.push('вход '+row.price[0]+', выход '+row.price[1]+' USD за миллион токенов');
    el(box,'p',desc.join(' · '));
    const t=row.timing;
    if(t)el(box,'p','Последняя задача · замеров '+t.calls+' · '+t.speed.toLocaleString('ru',{maximumFractionDigits:1})+
      ' ток/с · до первого токена '+t.first+' мс в среднем');
    if(!act){
      if(row.active)el(box,'strong','Выбрано');
      if(data.helper===row.id)el(box,'strong','Локальный помощник');
      continue;
    }
    const nav=el(box,'nav','','prefs-actions');
    const select=el(nav,'button',row.active?'Выбрано':'Выбрать',row.active?'':'primary');
    select.disabled=row.active;
    if(!row.active){
      select.setAttribute('aria-label','Выбрать '+row.id);
      select.onclick=async()=>{
        select.disabled=true;
        try{await act(id,'reply','/model '+row.id);d.close()}
        catch{status.textContent='Выбор устарел. Откройте список заново.'}
      };
    }
    const status=el(box,'p');
    status.setAttribute('role','status');
    if(cloud&&row.helper){
      const on=data.helper===row.id;
      const toggle=el(nav,'button',on?'Отключить помощника':'Сделать помощником',on?'primary':'');
      toggle.setAttribute('aria-pressed',String(on));
      toggle.onclick=async()=>{
        toggle.disabled=true;
        try{await act(id,'reply',on?'/split off':'/split use '+row.id);d.close()}
        catch{status.textContent='Выбор устарел. Откройте список заново.'}
      };
    }
    if(row.port){
      const probe=el(nav,'button','Проверить llama.cpp');
      const hardware=el(box,'div');
      hardware.setAttribute('aria-live','polite');
      probe.onclick=async()=>{
        hardware.replaceChildren();
        probe.disabled=true;status.textContent='Проверяем…';
        try{
          const result=await load({port:String(row.port),gpu:true});
          status.textContent=result.note;
          if('gpu' in result){
            el(hardware,'strong','Видеокарты этого ПК');
            if(!result.gpu?.length)el(hardware,'p','Сейчас нет данных о видеокартах.');
            else{
              el(hardware,'div','Учитываются все программы.');
              for(const c of result.gpu){
                const free=c.free??(c.used==null?null:Math.max(0,c.total-c.used));
                const load=c.load==null?'неизвестна':c.load+' %';
                el(hardware,'p','GPU '+c.index+' · загрузка '+load+' · '+
                  (free==null?'всего ':('свободно '+free+' из '))+c.total+' МиБ');
              }
            }
          }
        }
        catch{status.textContent='Проверка недоступна. Откройте окно заново.'}
        finally{probe.disabled=false}
      };
    }
  }
  if(act&&!data.general){
    const connect=el(d,'button','Подключить llama.cpp','primary');
    connect.onclick=async()=>{
      connect.disabled=true;
      try{
        const open=await loadModule('settings');
        if(!d.open)return;
        await open(id,request,send,act,loadModule,true,()=>d.open);
        d.close();
      }catch{el(d,'p','Не удалось открыть настройки. Закройте окно и повторите.');connect.disabled=false}
    };
  }
  d.showModal();
};
