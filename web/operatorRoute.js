// Loaded only with the node directory. Never read or save SSH credentials.
window.operatorRoute={
  history(body,data,el){
    if(data.installations?.length){
      const summary=el(body,'details');
      const status=row=>row.pending?'Установка выполняется…':row.result?.error||(row.result?.running&&row.result.autostart?'Оператор запущен, узел на связи.':'Запуск не подтверждён. Проверьте службу на узле.');
      const label=row=>row.name+(row.relay?' · Relay':'')+' · '+status(row);
      const latest=data.installations[0];
      const title=el(summary,'summary',label(latest));
      if(latest.result?.error)title.setAttribute('role','alert');
      for(const row of data.installations.slice(1))el(summary,'p',label(row));
      if(data.installations.length===1)el(summary,'small','Здесь сохраняются последние 12 установок до перезапуска агента.');
    }
  },
  pick(box,el,relays,field){
  const route=el(box,'label','Связь с агентом');
  const selectRoute=el(route,'select');
  selectRoute.style.cssText='display:block;width:100%;margin:4px 0 12px';
  el(selectRoute,'option','Напрямую · локальная сеть').value='';
  for(const entry of relays){
    const option=el(selectRoute,'option','Relay · '+entry.alias+(entry.online?(entry.operators?'':' · обновите Relay'):' · нет связи'));
    option.disabled=!entry.online||!entry.operators;
    option.value=entry.id;
  }
  const endpoint=field('Адрес Relay для узла');
  endpoint.placeholder='https://relay.example.org';
  const routeHint=el(box,'small');
  selectRoute.onchange=()=>{
    const entry=relays.find(r=>r.id===selectRoute.value);
    endpoint.parentElement.hidden=!entry;
    endpoint.readOnly=!!entry?.url;
    endpoint.value=entry?.url||'';
    routeHint.textContent=entry?'Узлу нужен исходящий HTTPS к Relay с поддержкой WebSocket. Укажите адрес, доступный с узла.':'Для внешнего узла выберите Relay. Сначала добавьте его в разделе Relay и обновите до 0.0.21 или новее.';
  };
  selectRoute.onchange();
    return error=>{
    let relay;
    if(selectRoute.value){
      try{
        const url=new URL(endpoint.value.trim());
        if(url.protocol!=='https:'||url.href!==url.origin+'/')throw Error();
        relay={id:selectRoute.value,origin:url.origin};
      }catch{error('Укажите HTTPS-адрес Relay без пути, параметров и данных входа.');return null}
    }
    return relay;
    };
  }
};
