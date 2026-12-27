// Lazy entry. Never navigate to, embed or evaluate a peer response.
function add(parent,tag,text){
  const element=document.createElement(tag);
  if(text!==undefined)element.textContent=text;
  parent.append(element);
  return element;
}

function choices(select,items,placeholder){
  select.replaceChildren(new Option(placeholder,''));
  for(const name of items)select.add(new Option(name,name));
  select.disabled=!items.length;
}

// Only public labels from explicit checks. Neither the tunnel nor its ticket is retained.
const samples=new Map();
function offers(body){
  const now=Date.now();
  for(const [key,row] of samples)if(now<row.at||now-row.at>=60000)samples.delete(key);
  if(!samples.size)return;
  add(body,'h3','Узлы · проверки за минуту');
  for(const row of samples.values()){
    const item=add(body,'div');
    add(item,'strong',row.title);
    add(item,'p',row.detail+' · '+new Date(row.at).toLocaleTimeString('ru-RU'));
    if(row.available)add(item,'p','Можно попробовать · '+row.name+' · место не зарезервировано');
  }
  return Math.min(...Array.from(samples.values(),r=>60000-(now-r.at)));
}

window.peers=async (_,read)=>{
  if(document.querySelector('dialog.peers'))return;
  if(!document.querySelector('link[href="/peers.css"]')){
    const link=add(document.head,'link');
    link.rel='stylesheet';
    link.href='./peers.css';
  }
  const dialog=add(document.body,'dialog');
  dialog.className='peers';
  dialog.setAttribute('aria-label','Узлы ZeroAgent');
  const top=add(dialog,'header');
  const title=add(top,'strong','Узлы ZeroAgent');
  const close=add(top,'button','Отключиться');
  const tools=add(dialog,'div');
  const nodes=add(tools,'select');
  nodes.setAttribute('aria-label','Удалённый узел');
  const projects=add(tools,'select');
  projects.setAttribute('aria-label','Удалённый проект');
  const refresh=add(tools,'button','Обновить узлы');
  const status=add(dialog,'p');
  status.setAttribute('role','status');
  const body=add(dialog,'section');
  const mode=add(body,'select');
  mode.setAttribute('aria-label','Задание узлу');
  mode.add(new Option('Вопрос без инструментов','chat'));
  mode.add(new Option('Задача с чтением проекта','read_task'));
  const reading=()=>mode.value==='read_task';
  const capacity=add(body,'button','Проверить модель узла');
  const info=add(body,'p');
  info.setAttribute('aria-live','polite');
  info.hidden=true;
  const chat=add(body,'div');
  const draft=add(chat,'input');
  draft.placeholder='Вопрос модели узла';
  draft.setAttribute('aria-label',draft.placeholder);
  draft.maxLength=2048;
  const send=add(chat,'button','Спросить узел');
  const scope=add(body,'p','Узел сможет искать и читать файлы в этом проекте. Лимит 24 576 токенов. Ответ приходит с другого компьютера.');
  const answer=add(body,'pre');
  answer.setAttribute('aria-label','Ответ узла');
  let ticket;
  const more=add(body,'button','Обновить события');
  const rows=add(body,'ol');
  rows.setAttribute('aria-label','События проекта');
  const files=add(body,'div');
  const path=add(files,'input');
  path.placeholder='Путь от корня проекта';
  path.setAttribute('aria-label',path.placeholder);
  const preview=add(files,'button','Прочитать файл');
  const text=add(body,'pre');
  const toggle=add(body,'button','Терминал проекта');
  if(document.documentElement.dataset.relay)toggle.hidden=true;
  const term=add(body,'section');
  term.className='console';
  term.hidden=true;
  const log=add(term,'pre');
  log.setAttribute('role','log');
  const prompt=add(term,'label','/');
  const line=add(term,'input');
  line.setAttribute('aria-label','Команда терминала');
  line.autocomplete='off';
  line.spellcheck=false;
  line.maxLength=1024;
  let socket;
  function write(s){
    log.textContent=(log.textContent+s+'\n').slice(-16384);
    log.scrollTop=log.scrollHeight;
  }
  function stop(){
    const ws=socket;
    socket=null;
    ws?.close();
    term.hidden=true;
    toggle.textContent='Терминал проекта';
    line.value=log.textContent='';
  }
  toggle.onclick=async()=>{
    if(socket){stop();return;}
    const target={session,peer:nodes.value,project:projects.value};
    toggle.disabled=true;
    try{
      const ticket=await callTerminal(target);
      if(!dialog.open || session!==target.session || nodes.value!==target.peer || projects.value!==target.project)return;
      const ws=socket=new WebSocket('/api/terminals/'+ticket.id);
      term.hidden=false;
      toggle.textContent='Закрыть терминал';
      prompt.textContent=target.peer+' / '+target.project;
      line.disabled=true;
      ws.onopen=()=>ws.send(ticket.secret);
      ws.onmessage=e=>{
        if(ws!==socket)return;
        const reply=JSON.parse(e.data);
        write(reply.error||reply.text);
        if(!reply.error)prompt.textContent=target.peer+' / '+target.project+' /'+reply.cwd+' >';
        line.disabled=false;
        line.focus();
      };
      ws.onclose=()=>{
        if(ws!==socket)return;
        line.disabled=true;
        socket=null;
        write('Сеанс закрыт.');
        toggle.textContent='Терминал проекта';
      };
    }catch{status.textContent='Не удалось открыть терминал.';}
    finally{toggle.disabled=false;}
  };
  line.onkeydown=e=>{
    if(e.key!=='Enter' || e.isComposing || socket?.readyState!==WebSocket.OPEN)return;
    e.preventDefault();
    const cmd=line.value.trim();
    line.value='';
    if(!cmd)return;
    if(cmd==='clear'){log.textContent='';return;}
    if(cmd==='exit'){stop();return;}
    write('> '+cmd);
    line.disabled=true;
    socket.send(cmd);
  };
  const callTerminal=data=>read(data,undefined,'terminals');
  let session,after='0',busy=false;
  const call=data=>read(data,undefined,'peers');
  const query=q=>call({method:'query',session,peer:nodes.value,query:q});
  const disconnect=()=>session && call({method:'disconnect',session}).catch(()=>{});
  close.onclick=()=>dialog.close();
  dialog.addEventListener('close',()=>{stop();disconnect();dialog.remove();},{once:true});
  dialog.showModal();
  function resetJob(){
    scope.hidden=!reading();
    info.hidden=true;
    info.textContent='';
    draft.placeholder=reading()?'Задача для чтения':'Вопрос модели узла';
    draft.setAttribute('aria-label',draft.placeholder);
    send.textContent=reading()?'Поручить чтение':'Спросить узел';
    answer.textContent='';
    ticket=null;
  }
  mode.onchange=()=>{
    resetJob();
    status.textContent=nodes.value+' / '+projects.value;
  };
  function clear(){
    stop();
    title.textContent=nodes.value?'Узел · '+nodes.value:'Узлы ZeroAgent';
    body.hidden=!projects.value;
    mode.value='chat';
    resetJob();
    path.value=text.textContent='';
    draft.value='';
    after='0';
    more.textContent='Обновить события';
    rows.replaceChildren();
  }
  async function run(work){
    if(busy)return;
    busy=true;
    for(const item of [refresh,nodes,projects,more,preview,path,mode,draft,send,capacity])item.disabled=true;
    status.textContent='Запрос через локальный агент…';
    try{await work();}
    catch{status.textContent='Нет связи. Обновите список узлов.';}
    finally{
      busy=false;
      nodes.disabled=nodes.length<2;
      projects.disabled=projects.length<2;
      refresh.disabled=more.disabled=preview.disabled=path.disabled=false;
      mode.disabled=capacity.disabled=draft.disabled=send.disabled=false;
    }
  }
  async function connect(){
    samples.clear();
    window.peers.last='Проверка узлов не завершена';
    const known=Array.from(nodes.options,o=>o.value);
    choices(nodes,[],'Узел');
    choices(projects,[],'Проект');
    clear();
    let response;
    try{response=await call({method:'connect'})}
    catch(e){if(dialog.open)window.peers.last='Проверка узлов не удалась';throw e}
    session=response.session;
    if(!dialog.open){disconnect();return;}
    if(response.error){window.peers.last='Проверка узлов не удалась';status.textContent=response.error;return;}
    const names=response.names;
    window.peers.last='Узлы на '+new Date().toLocaleString('ru-RU')+' · '+
      (names.slice(0,3).join(', ')||'нет других узлов')+(names.length>3?' и ещё '+(names.length-3):'');
    choices(nodes,response.names,'Выберите узел');
    const fresh=response.names.filter(n=>!known.includes(n));
    status.textContent=fresh.length?'Подключены · '+fresh.join(', '):
      response.names.length?'Выберите узел.':'Других агентов с моделями нет. Управляемые серверы находятся в разделе «Узлы».';
  }
  async function events(){
    const result=await query({type:'events',project:projects.value,after});
    if(result.error){status.textContent=result.error;return;}
    for(const row of result.rows){
      add(rows,'li','#'+row.seq+'  '+row.kind+'  '+row.run);
      if(rows.childElementCount>256)rows.firstChild.remove();
    }
    after=result.after;
    rows.scrollTop=rows.scrollHeight;
    more.textContent=result.more?'Следующие события':'Обновить события';
    status.textContent='Удалённый проект · '+nodes.value+' / '+projects.value+
      (after==='0'?' · событий пока нет':' · до #'+after);
  }
  refresh.onclick=()=>run(connect);
  nodes.onchange=()=>run(async()=>{
    choices(projects,[],'Проект');
    clear();
    if(!nodes.value){status.textContent='Выберите узел.';return;}
    const result=await query({type:'projects'});
    if(result.error){status.textContent=result.error;return;}
    choices(projects,result.names,'Выберите проект');
    status.textContent=result.names.length?'Выберите проект.':'Нет доступных проектов.';
  });
  projects.onchange=()=>run(async()=>{
    clear();
    if(projects.value)await events();
    else status.textContent='Выберите проект.';
  });
  more.onclick=()=>run(events);
  capacity.onclick=()=>run(async()=>{
    info.hidden=true;
    info.textContent='';
    const name=nodes.value;
    const title=name+' / '+projects.value+(reading()?' · чтение':' · вопрос');
    samples.delete(name);
    const result=await query({type:'resources',project:projects.value,read:reading()});
    if(!dialog.open)return;
    if(result.error){
      status.textContent=result.error+(reading()?' Нужны run, files.read и публикация модели.':' Проверьте доступ к чату и публикацию модели.');
      return;
    }
    const {model,worker_free,slots,context_tokens}=result.resources;
    const data=[model, worker_free?'исполнитель свободен':'исполнитель занят',
      slots?'свободно слотов '+slots.free+' из '+slots.total:'нет данных о слотах'];
    if(context_tokens)data.push('контекст до '+context_tokens+' токенов');
    if(samples.size>=5)samples.delete(samples.keys().next().value);
    samples.set(name,{name,title,at:Date.now(),detail:data.join(' · '),available:worker_free&&slots?.free>0});
    info.textContent=data.join(' · ')+' · '+new Date().toLocaleTimeString();
    info.hidden=false;
    status.textContent='Доступность на момент проверки. Слот не зарезервирован.';
  });
  draft.oninput=()=>{ticket=null;};
  send.onclick=()=>run(async()=>{
    const project=projects.value;
    const question=draft.value.trim();
    if(!question){status.textContent=reading()?'Введите задачу.':'Введите вопрос.';return;}
    if(new TextEncoder().encode(JSON.stringify(question)).length>3002){
      status.textContent='Сократите запрос до 3000 байт.';return;
    }
    answer.textContent='';
    samples.clear();
    ticket??=(await call({method:'ticket'})).command_id;
    if(!dialog.open)return;
    const args={type:mode.value,project,command_id:ticket};
    let response=await query({...args,[reading()?'goal':'question']:question});
    for(let i=0;response.pending && dialog.open && i<240;i++){
      const state=response.receipt;
      status.textContent=nodes.value+' / '+project+' · '+state.status+' · '+(state.tokens??0)+' токенов';
      await new Promise(resolve=>setTimeout(resolve,1000));
      if(!dialog.open)return;
      response=await query(args);
    }
    if(response.error || response.pending){
      status.textContent=(response.error||'Время ожидания истекло')+' · Повторите без изменения запроса. Нужны '+
        (reading()?'run, files.read':'chat')+' и worker_model.';
      return;
    }
    const r=response.receipt;
    status.textContent=nodes.value+' / '+project+' · '+r.status+' · '+r.run;
    answer.textContent=(r.answer??'Ответа нет.')+(r.truncated?'\n[Ответ сокращён]':'');
    ticket=null;
  });
  preview.onclick=()=>run(async()=>{
    text.textContent='';
    const result=await query({type:'preview',project:projects.value,file:path.value});
    status.textContent=result.error?result.error+' · Нужны files.read и текст UTF-8 до 1 МиБ.':
      'Файл · '+nodes.value+' / '+projects.value+' / '+path.value;
    text.textContent=result.text??'';
  });
  await run(connect);
};
window.peers.offers=offers;
