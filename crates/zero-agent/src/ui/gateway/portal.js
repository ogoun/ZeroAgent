'use strict';
const q=s=>document.querySelector(s),agent=q('#agent'),code=q('#code'),device=q('#device'),ask=q('#request'),enter=q('#enter');
const ru=(localStorage.getItem('relay.language')||navigator.language).startsWith('ru'),t=(en,r)=>ru?r:en;
if(ru){
  document.documentElement.lang='ru';
  for(const el of document.querySelectorAll('[data-ru]'))el.textContent=el.dataset.ru;
  q('#lang').textContent='EN';
}
q('#lang').onclick=()=>{localStorage.setItem('relay.language',t('ru','en'));location.reload()};
device.value=localStorage.getItem('relay.device')||(/Mobile|Android/i.test(navigator.userAgent)?t('Phone','Телефон'):t('Browser','Браузер'));
const report=s=>q('[role=status]').textContent=s;
let busy=false,listed='';
async function load(){
  if(busy)return;
  try{
    const response=await fetch('/agents');
    if(!response.ok)throw Error();
    const list=await response.json();
    if(listed===JSON.stringify(list))return;
    listed=JSON.stringify(list);
    const prev=agent.value||new URLSearchParams(location.search).get('agent');
    q('nav').replaceChildren();agent.replaceChildren();
    for(const {name,known} of list){
      agent.add(new Option(name,name,false,prev===name));
      if(known){
        const a=document.createElement('a');
        a.href='/a/'+name+'/';
        a.textContent=t('Open ','Открыть ')+name+' →';
        q('nav').append(a);
      }
    }
    ask.disabled=enter.disabled=!list.length;
    report(list.length?'':t('No agents online. This page will refresh automatically.','Нет агентов на связи. Список обновится автоматически.'));
  }catch{listed='';report(t('Relay unavailable','Нет связи с Relay'))}
}
async function send(login){
  if(busy||!agent.value)return;
  if(!login)code.value='';
  busy=ask.disabled=enter.disabled=agent.disabled=true;
  const path='/a/'+agent.value+'/';
  try{
    const res=await fetch(path+(login?'login':'code'),{method:'POST',body:login?JSON.stringify({name:device.value.trim(),code:code.value}):''});
    if(res.status===429)return report(t('A request is already pending. Dismiss it on the agent or wait.','Код уже запрошен. Отклоните запрос на агенте или подождите.'));
    if(res.status===401)return report(t('Wrong or expired code. Use the same browser that requested it.','Неверный или просроченный код. Используйте тот же браузер, где запросили код.'));
    if(!res.ok)throw Error();
    if(login){
      localStorage.setItem('relay.device',device.value.trim());
      localStorage.setItem('zero.appearance.v1',JSON.stringify({...JSON.parse(localStorage.getItem('zero.appearance.v1')||'{}'),language:ru?'ru':'en'}));
      location.replace(path);
    }else{
      report(t('Check the local agent window or console. The code expires in five minutes.','Код в окне агента и консоли действует пять минут.'));
      code.focus();
    }
  }catch{report(t('Connection failed. Check the agent.','Не удалось подключиться. Проверьте агент.'))}
  finally{busy=ask.disabled=enter.disabled=agent.disabled=false}
}
ask.onclick=()=>send(false);
q('form').onsubmit=e=>{e.preventDefault();send(true)};
agent.onchange=()=>{code.value='';report('')};
load();setInterval(load,5000);
