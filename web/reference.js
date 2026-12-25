window.reference=async(id,request,reference)=>{
  const {help,scheduler}=await request({id,reference},undefined,'settings');
  if(document.querySelector('dialog[open]'))return;
  const d=document.createElement('dialog');
  d.className='palette';
  d.onclose=()=>d.remove();
  const header=document.createElement('header');
  const title=document.createElement('h2');
  title.textContent=help?'Все команды':'Планировщик';
  const close=document.createElement('button');
  close.textContent='Закрыть';close.onclick=()=>d.close();
  header.append(title,close);
  const area=document.createElement('section');
  area.style.whiteSpace='pre-wrap';
  const states={pending:'Ожидание',checking:'Проверка',idle:'Свободен',busy:'В работе',interrupted:'Прервано',error:'Ошибка'};
  area.textContent=help||(scheduler?scheduler.projects.map(p=>p.id+' · '+(states[p.state]||p.state)).join('\n'):'Планировщик в этом процессе не запущен.');
  d.append(header,area);document.body.append(d);d.showModal();
};
