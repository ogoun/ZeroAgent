window.resources=async(id,request,operators,act,loadModule)=>{
  if(document.querySelector('dialog[open]'))return;
  function el(root,tag,text=''){
    const node=document.createElement(tag);node.textContent=text;root.append(node);return node;
  }
  if(!document.getElementById('resources-style')){
    const css=el(document.head,'link');css.id='resources-style';css.rel='stylesheet';css.href='./resources.css';
  }
  const ctrl=new AbortController();
  const d=el(document.body,'dialog');
  d.className='palette res';d.setAttribute('aria-label','Ресурсы');
  let timer,expiry;
  d.onclose=()=>{clearTimeout(timer);clearTimeout(expiry);ctrl.abort();d.remove()};
  const top=el(d,'header');
  el(top,'h2','Ресурсы');
  const update=el(top,'button','Обновить');
  const close=el(top,'button','×');
  close.setAttribute('aria-label','Закрыть ресурсы');
  close.onclick=()=>d.close();
  const status=el(d,'small','Измеряем нагрузку…');
  status.setAttribute('role','status');
  const body=el(d,'section');
  body.tabIndex=0;
  if(operators)el(d,'button','Подключиться к узлам · Оператор').onclick=()=>{d.close();operators()};
  const connect=el(d,'button','Модели других агентов');
  connect.onclick=async()=>{
    connect.disabled=true;
    try{
      const open=await loadModule('peers');
      if(!d.open)return;
      d.close();
      await open(id,request);
    }catch{connect.disabled=false;status.textContent='Не удалось открыть список узлов'}
  };
  const offers=document.createElement('div');
  function compare(){
    offers.replaceChildren();
    const delay=window.peers?.offers(offers);
    offers.hidden=!delay;
    if(delay)expiry=setTimeout(compare,delay);
  }
  const cat={za_home:'Данные агента',models:'Модели',project_work:'Проект',spill:'Вывод команд',worktrees:'Рабочие копии',
    uv_cache:'Кеш uv',cargo_cache:'Кеш Cargo',browser_profiles:'Браузер'};
  const reasons={queued:'ждёт места',cooldown:'пауза',resource:'ждёт ресурсов',vram:'не хватает видеопамяти',
    ram:'не хватает памяти',cpu:'занят процессор',disk:'мало места',failed:'отклонён',granted:'место выдано'};
  const priority={interactive:'Диалог',top:'Основной агент',orchestrator:'Координатор',worker:'Исполнитель',job:'Задание',arena:'Арена'};
  const fmt=n=>n.toLocaleString('ru-RU',{maximumFractionDigits:1});
  const size=n=>n==null?'нет замера':n<1048576?fmt(Math.ceil(n/1024))+' КиБ':n<1073741824?fmt(n/1048576)+' МиБ':fmt(n/1073741824)+' ГиБ';
  const time=t=>t?' · '+new Date(t).toLocaleTimeString('ru-RU'):'';
  const pct=n=>n==null?'нет замера':Math.round(n)+' %';
  function line(label,detail,n){
    const row=el(body,'div');
    el(row,'strong',label);
    el(row,'p',detail);
    if(n!=null){
      const bar=el(row,'progress');
      bar.max=100;bar.value=n;
      bar.setAttribute('aria-label',label);
    }
  }
  function capacity(label,free,total){
    const used=total&&free!=null?100*(1-free/total):null;
    line(label,(used==null?'':'Занято '+pct(used)+' · ')+(free==null?'Всего ':'свободно '+size(free)+' из ')+size(total),used);
  }
  function show({active,groups,sample:s}){
    const offset=body.scrollTop;
    body.replaceChildren();
    status.textContent='Этот компьютер'+time(s?.time)+(active?' · каждые 2 с':' · разовый замер');
    if(active){
      el(body,'h3','Очередь модели');
      for(const g of groups){
        line(g.kind==='local'?'Локальная':'Облачная','Занято '+g.active+' из '+g.limit+' · ожидают '+g.waiting+(g.cooldown?' · пауза '+Math.ceil(g.cooldown/1000)+' с':''));
        for(const w of g.queue)el(body,'p','#'+w.position+' · '+priority[w.priority]+' · '+reasons[w.reason]+' · '+Math.floor(w.wait/1000)+' с');
      }
      if(!groups.length)el(body,'p','Нет подключений');
    }
    body.append(offers);
    if(!s)return el(body,'p','Нет данных монитора');
    const {ram,cpu}=s;
    line('Процессор',cpu?pct(cpu.usage_percent)+' · ядер '+cpu.cores:'Первый замер…',cpu?.usage_percent);
    capacity('Оперативная память',ram.available,ram.total);
    if(!s.gpu?.length)line('Видеокарта',s.gpu_time?'Нет данных':'Первый замер…');
    for(const c of s.gpu||[]){
      line('Видеокарта '+c.index+time(s.gpu_time),pct(c.load)+(c.temp==null?'':' · '+c.temp+' °C'),c.load);
      const free=c.free??(c.used==null?null:Math.max(c.total-c.used,0));
      capacity('Видеопамять',free==null?null:free*1048576,c.total*1048576);
    }
    el(body,'h3','Диски'+time(s.disk_time));
    for(const [i,v] of s.volumes.entries()){
      const roles=v.roles.map(k=>cat[k]).join(', ');
      capacity((v.drive?v.drive+':':'Том '+(i+1))+(roles?' · '+roles:''),v.available,v.total);
      if(v.read!=null||v.write!=null)el(body,'p',[v.read!=null&&'Чтение '+size(v.read)+'/с',v.write!=null&&'запись '+size(v.write)+'/с'].filter(Boolean).join(' · '));
    }
    if(!s.volumes.length)el(body,'p','Нет замера');
    el(body,'h3','Данные на диске'+time(s.usage_time));
    for(const c of s.categories)if(c.bytes!=null)el(body,'p',cat[c.name]+' · '+(c.partial?'не менее ':'')+size(c.bytes));
    if(!s.categories.some(c=>c.bytes!=null))el(body,'p','Нет замера');
    body.scrollTop=offset;
  }
  async function load(){
    update.disabled=true;
    try{
      const data=await request({id,resources:true},ctrl.signal,'settings');
      if(!d.open)return;
      show(data);
      update.hidden=data.active;
      if(data.active)timer=setTimeout(load,2000);
      else update.disabled=false;
    }catch{status.textContent='Замер остановлен. Откройте окно заново.';update.hidden=true}
  }
  update.onclick=load;
  compare();
  d.showModal();
  await load();
};
