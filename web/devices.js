// The QR bitmap and the separate code only live in this dialog.
window.devices=async(_,request)=>{
  if(document.querySelector('dialog[open]'))return;
  function add(root,tag,text=''){
    const node=document.createElement(tag);node.textContent=text;root.append(node);return node;
  }
  const d=add(document.body,'dialog');
  d.className='palette device';
  d.setAttribute('aria-label','Подключить телефон');
  const top=add(d,'header');
  add(top,'h2','Подключить телефон');
  const close=add(top,'button','×');
  close.setAttribute('aria-label','Закрыть');
  close.onclick=()=>d.close();
  const info=add(d,'section');
  info.style.overflow='auto';
  const status=add(d,'p');
  status.setAttribute('role','status');
  const bar=add(d,'footer');
  const action=add(bar,'button');
  action.className='primary';
  const ctrl=new AbortController();
  let timer,link;
  d.onclose=()=>{clearTimeout(timer);ctrl.abort();d.remove()};
  d.showModal();
  function draw(data){
    info.replaceChildren();
    if(data.secondary){
      add(info,'p','Этот телефон подключён к сеансу. Управляйте доступом с компьютера.');
      return;
    }
    if(data.paired){
      add(info,'p','Отключение закроет доступ телефона к этому сеансу. Задача продолжится.');
      return;
    }
    const address=location.host;
    add(info,'p','1. В SSH-клиенте телефона подключитесь к компьютеру и настройте локальную переадресацию. Оставьте туннель открытым.');
    add(info,'strong',address+' → '+address);
    add(info,'p','2. Отсканируйте QR-код на телефоне и введите восемь цифр с этого экрана. Телефон получит управление текущим сеансом, включая подтверждения.');
    if(!data.url)return;
    const c=add(info,'canvas');
    c.setAttribute('aria-label','QR-код для входа');
    const size=data.rows.length;
    c.width=c.height=(size+8)*6;
    Object.assign(c.style,{display:'block',width:'min(100%, 236px)',margin:'auto'});
    const ctx=c.getContext('2d');
    ctx.fillStyle='white';ctx.fillRect(0,0,c.width,c.height);ctx.fillStyle='black';
    data.rows.forEach((row,y)=>Array.from(row,(v,x)=>{if(v==='1')ctx.fillRect((x+4)*6,(y+4)*6,6,6)}));
    const code=add(info,'strong',data.code);
    Object.assign(code.style,{display:'block',textAlign:'center',letterSpacing:'.16em',fontSize:'1.4em'});
    const more=add(info,'details');
    add(more,'summary','Если камера не открывает ссылку');
    add(more,'code',data.url).style.overflowWrap='anywhere';
  }
  async function load(command){
    clearTimeout(timer);
    action.disabled=true;
    try{
      const data=await request(command,ctrl.signal,'device');
      if(!d.open)return;
      if(data.pending){
        status.textContent='Осталось секунд · '+data.remaining;
        timer=setTimeout(()=>load('poll'),1000);
        return;
      }
      const key=data.url||data.paired||false;
      if(link!==key){link=key;draw(data)}
      status.textContent=data.url?'Осталось секунд · '+data.remaining:data.paired?(data.online?'Телефон на связи':'Доступ выдан · телефон не в сети'):'';
      action.hidden=!!data.secondary;
      action.textContent=data.paired?'Отключить телефон':data.url?'Отменить приглашение':'Создать QR-код';
      action.onclick=()=>load(key?'revoke':'invite');
      if(key)timer=setTimeout(()=>load(data.url?'poll':'status'),data.url?1000:3000);
    }catch{
      info.replaceChildren();link=undefined;
      status.textContent='Не удалось получить состояние. Проверьте соединение.';
      action.textContent='Обновить';action.onclick=()=>load('status');
    }finally{action.disabled=false}
  }
  await load('status');
};
