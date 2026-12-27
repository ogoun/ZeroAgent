// No markup or links in untrusted notes. Keep the final answer independent of this card.
function add(parent,tag,text){
  const node=document.createElement(tag);
  if(text!=null)node.textContent=text;
  parent.append(node);
  return node;
}
function loadStyles(){
  if(!document.getElementById('calendar-style')){
    const link=document.createElement('link');
    link.id='calendar-style';link.rel='stylesheet';link.href='./feedCard.css';
    document.head.append(link);
  }
}
function calendar(node,data){
  node.open=true;
  add(node,'summary',data.heading);
  add(node,'small',data.note);
  const ol=add(node,'ol');
  for(const slot of data.slots){
    const li=add(ol,'li');
    if(slot.job!=null){
      add(li,'b','Задание #'+slot.job);
      li.append(' · '+slot.status);
      add(li,'br');
    }
    const time=add(li,'time',slot.date.replace('T',' ').replace('[',' · ').replace(']',''));
    time.dateTime=slot.date.split('[')[0];
  }
}
function price(c){
  if(c?.known_usd==null)return 'Стоимость неизвестна';
  const usd=c.known_usd, amount=usd>0&&usd<0.000001?'< 0,000001':usd.toLocaleString('ru-RU',{maximumFractionDigits:6});
  return (c.unpriced||c.metered<c.requests?'Известная часть · ':'Стоимость · ')+amount+' USD';
}
function brief(node,{run,status,issues,rest,facts,offline}){
  const f=facts||{}, c=f.cost;
  const m=f.memory;
  const attention=status!=='done'||issues.length||rest||!facts||f.incomplete||f.errors||f.limits||m?.reason==='unavailable'||m?.refused;
  const risk=f.commands||f.writes||f.outside||f.grants;
  const state={partial:'Выполнено частично',blocked:'Работа заблокирована',failed:'Ошибка выполнения'}[status];
  const used=m?.reads||m?.searches||m?.hits;
  const label=state||(m?.reason==='unavailable'?'Память недоступна':attention?'Требует внимания':risk?'Проверьте действия':
    f.edits?'Файлы изменены':used&&m.level&&m.level!=='L0'&&c?.known_usd==null?'Память · '+m.level:price(c));
  add(node,'summary','Важно знать · '+label);
  node.open=!!(attention||risk||f.edits||c?.known_usd>0);
  node.classList.toggle('failed',!!attention);
  if(!facts)add(node,'div','Не удалось получить сведения из журнала.');
  if(f.incomplete)add(node,'div','Есть действия с неполными данными.');
  const counts=[];
  for(const [key,title] of Object.entries({
    edits:'Правки файлов',checkpoints:'Контрольные точки',commands:'Запуски команд',web:'Веб-запросы',
    writes:'Записи в память',outside:'Обращения за пределы проекта',approvals:'Одобрения',grants:'Выданные права',
    limits:'Срабатывания лимита',errors:'Ошибки инструментов'
  }))if(f[key])counts.push(title+' · '+f[key]);
  if(counts.length)add(node,'small',counts.join('   /   '));
  if(m&&(m.level||m.recalls||m.reads||m.searches||m.refused)){
    const stats=['Память',m.level,offline];
    if(m.recalls)stats.push('Подсказки с данными · '+m.hits+' из '+m.recalls);
    if(m.searches)stats.push('Поиск · '+m.searches);
    if(m.reads)stats.push('Чтение · '+m.reads);
    if(m.refused)stats.push('Отказы · '+m.refused);
    if(m.incomplete)stats.push('Неполные данные');
    add(node,'small',stats.filter(Boolean).join(' · '));
    if(node.openSource&&run)add(node,'button','История памяти').onclick=()=>node.openSource({run,history:true});
  }
  if(node.openSource&&f.edits){
    const links=add(node,'div');
    const files=add(links,'button','Открыть файлы');
    files.onclick=()=>node.openSource('files');
    if(f.checkpoints){
      const points=add(links,'button','Сравнить со снимком');
      points.onclick=()=>node.openSource('checkpoints');
    }
  }
  if(f.commands||f.writes||f.web)add(node,'div','Восстановление файлов не отменяет внешние действия.');
  if(node.openSource&&f.outside)add(node,'button','Доступ за пределами проекта').onclick=()=>node.openSource('outside');
  else if(f.grants)add(node,'div','Проверьте границы доступа к проекту.');
  if(f.errors||f.limits)add(node,'div','Проверьте, какие шаги удалось закончить.');
  if(issues.length||rest){
    add(node,'b','Открытые вопросы по оценке модели');
    for(const text of issues)add(node,'div','• '+text);
    if(rest)add(node,'small','Ещё пунктов · '+rest);
  }
  if(c){
    const usage=c.metered?' · вход '+c.input+' · выход '+c.output:'';
    add(node,'small',price(c)+' · запросов к модели '+c.requests+usage+' · с учётом исполнителей');
  }
  if(node.openSource&&run)add(node,'button','Детали задачи').onclick=()=>node.openSource({run});
}
window.feedCard=(node,{kind,text})=>{
  node.replaceChildren();
  if(kind!=='brief')loadStyles();
  if(kind==='memory_session'){
    try {
      const url=new URL(text);
      if(!['http:','https:'].includes(url.protocol) || url.username || url.password || url.search ||
        !/^#\/sessions\/za-[a-f0-9]{16}-[a-f0-9-]{36}$/.test(url.hash))throw Error();
      Object.assign(add(node,'a','Открыть сеанс · '+url.host+' ↗'),
        {href:url.href,target:'_blank',rel:'noopener noreferrer'});
    }catch{node.textContent='Некорректная ссылка на сеанс.'}
    return;
  }
  (kind==='calendar'?calendar:brief)(node,JSON.parse(text));
};
