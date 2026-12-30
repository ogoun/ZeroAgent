<script>
  import { tick } from 'svelte';
  let treeModule;
  const treeView=()=>treeModule??=import('./Tree.svelte');
  import { act, activeTree, hasLink, pair, paired, listen, instance, remote,room,selectRoom } from './session.js';
  let history;

  let code = $state(''), connection = $state(paired ? 'connecting' : 'login');
  let updateError = $state('');
  let error = $state(''), sending = $state(false), draft = $state(''), reply = $state('');
  let project = $state(''), session = $state.raw({});
  let general = $state(false), offline = $state(false);
  let drafts = $state([]);
  let selected=$state(room());
  let saved = $derived(drafts.filter(d=>d.project===project && d.general===general && (d.room||'')===selected));
  let file=$state(null), reading=$state(false);
  let canSubmit=$derived(taskReady && (!!draft.trim() || file?.some(f=>f.image)));
  let canSave = $derived(!file && !reading && !!project && !!draft.trim() && !sending && drafts.length<20 && draft.length<=32768);
  let impact = $state('');
  let choices = $state(null), approval = $state(false), reason = $state('');
  let feeds=$state([[],[]]);
  let feed = $derived(feeds[+general]), question = $state(null), active = $state(0), menu = $state(false);
  let acceptsInput = $state(false), correction = $state(false), liveMode = $state('');
  let stopRequest = $state(null);
  let stopping = $derived(stopRequest?.action ?? '');
  let steering = $derived(acceptsInput && !stopping);
  let showTree = $state(false);
  let latestPlan = $state(null);
  function reviseStep(step) {
    draft=draft?'Замени шаг «'+step+'» на «'+draft.trim()+'»':'Отмени шаг «'+step+'»';
    correction=true;
    field?.focus();
  }
  let canSteer = $derived(!busy && active && steering && !!draft.trim() && !question);
  let stream = $state(), field = $state(), focusInput;
  let followTail = true, messages = $state(), pinnedTop = 0;
  function follow(){
    if(stream && followTail && document.getSelection()?.isCollapsed){
      stream.scrollTop=stream.scrollHeight;
      pinnedTop=stream.scrollTop;
    }
  }
  function scrolled(){
    // A queued scroll event can see newer content at the same position.
    // Only motion away from our last pinned position can detach the reader.
    if(!followTail || stream.scrollTop<pinnedTop)
      followTail=stream.scrollHeight-stream.scrollTop-stream.clientHeight<3;
    if(followTail)pinnedTop=stream.scrollTop;
  }
  $effect(()=>{
    if(!stream || !messages)return;
    let frame;
    const resize=new ResizeObserver(()=>{cancelAnimationFrame(frame);frame=requestAnimationFrame(follow)});
    resize.observe(stream);
    resize.observe(messages);
    return ()=>{resize.disconnect();cancelAnimationFrame(frame)};
  });
  let joined = $state(false);
  let online = $derived(connection === 'online');
  let busy = $derived(!online || sending);
  let blockApproval = $derived(busy || !!reason.trim());
  let ready = $derived(question?.kind === 'ready');
  let form = $derived(question?.kind === 'form');
  let promptTitle = $derived(question?.kind==='confirm'?'Требуется подтверждение':
    choices?.previews?'Выберите задачу':choices?'Выберите вариант или напишите ответ':form?'Заполните поле':'Нужен ответ');
  let taskReady = $derived(!busy && ready && !reading);
  let allowed = $derived(taskReady && !file);
  let local = $state(false);
  let viewId = $derived(online && !general && (local && active || (ready || project) && question?.id));
  let browserId = $derived(viewId && !reading && (!question || ready) && viewId);
  const workspace = cmd => /^\/(files|results|checkpoints|checks|migrations)$/.test(cmd);
  let folder = $derived(project.split(/[/\\]/).pop() || project);
  let unavailable=$derived(ready&&navigation?.failure(feed,session.model));
  let status = $derived(connection === 'exit' ? 'Завершено' : !online ? 'Восстановление связи' :
    unavailable&&!unavailable.resolved?'Модель недоступна':ready ? 'Готов к работе' : question ? 'Нужен ответ' : 'В работе');

  let navigation=$state.raw();
  const groups=$derived(navigation?.groups(session)??[]);
  const navLoaded=loadModule('projectNav').then(m=>{history=m.composerHistory();navigation=m});
  function modeSelect(node,mode){
    loadModule('taskMode').then(render=>{
      if(node.isConnected)render(node,!!active,()=>mode,send);
    }).catch(()=>error='Не удалось открыть сведения');
    return {update(value){node.value=mode=value}};
  }
  // Views never reply to a waiting prompt. Only commands without a view require a free composer.
  function available(cmd){
    if(workspace(cmd))return !!browserId && !busy;
    if(general)return allowed && (cmd.startsWith('/project') || ['/back','/resources','/new','/model','/help'].includes(cmd));
    return allowed || !!viewId && navigation?.snapshot.test(cmd);
  }
  const find=s=>document.querySelector(s);
  function sheet(name){
    const href='./'+name+'.css';
    if(!find('link[href="'+href+'"]'))asset('link',{rel:'stylesheet',href});
  }
  function asset(tag,props){
    return document.head.appendChild(Object.assign(document.createElement(tag),props));
  }
  async function loadModule(name){
    if(!window[name])await new Promise((onload,onerror)=>asset('script',{type:'module',src:(document.documentElement.lang==='ru'?'./ru/':'./')+name+'.js',onload,onerror}));
    return window[name];
  }
  let renderer;
  function renderItem(node,{text,origin,kind}){
    if(origin)node.openSource=target=>{
      if(origin!==project || general)error='Откройте исходный проект.';
      else if(target.run?viewId:browserId)panel(target.history?'memory':target.run?'taskDetails':'workspace',target);
    };
    if(kind==='delta')(renderer??=loadModule('markdown')).then(init=>init(node,activeTree,text,loadModule),()=>{
      renderer=null;
      node.textContent=text;
    });
    else loadModule('feedCard').then(render=>render(node,{kind,text}),()=>node.textContent='Не удалось открыть сведения');
  }
  async function panel(name,view){
    const id=viewId||question?.id||active, root=project,key=room();
    sheet('palette');
    if(name==='newProject'||name==='taskDetails')sheet(name);
    if(name==='models'||name==='settings')sheet('settings');
    menu=false;
    try{
      const open=await loadModule(name);
      if(key!==room())return;
      if(name==='workspace'){
        if(browserId && root===project)open(()=>browserId,activeTree,view,ready && act,loadModule,
          allowed && (data=>{if(allowed && question.id===id){if(typeof data==='string')draft+=draft?'\n'+data:data;else file=[data];field?.focus()}}),()=>[active,feed,root]);
      }else if(name==='devices'||(viewId||question?.id||active)===id)
        await open(id,activeTree,view,allowed?act:null,loadModule,name==='projects'?choose:undefined);
      else if(name==='sessionLink')view?.close();
    }catch{if(name==='sessionLink')view?.close();error='Не удалось открыть окно.';}
  }

  function showCommands() {
    if (allowed||viewId) panel('commands', {groups,available,general,send:navigate});
  }
  function save() {
    if (!canSave) return;
    drafts.push({project,general,text:draft,room:room()});
    draft='';
  }
  function restore(item) {
    if (file || reading || sending || !saved.includes(item)) return;
    const text=item.text;
    if (draft.trim()) item.text=draft;
    else drafts=drafts.filter(d=>d!==item);
    draft=text;
    field?.focus();
  }
  function shortcut(e) {
    if (e.isComposing || e.repeat || e.defaultPrevented || find('dialog[open]')) return;
    if (e.key==='Escape') {
      if(menu) menu=false;
      else if(e.target===field && question?.kind==='confirm')return;
      else if(form) send('','dismiss');
      else if(!busy && question?.kind==='confirm') reject();
      else if(!busy && choices){
        const i=choices.labels.findIndex(s=>/^отмен(а|ить)$/i.test(s.trim()));
        if(i>=0)send(choices.numbered?String(i+1):choices.labels[i]);
      }else if(showTree)showTree=false;
      else if(active && !question && !busy && !stopping && !draft && !document.fullscreenElement){
        e.preventDefault();send('','pause');
      }
    }
    else if ((e.ctrlKey || e.metaKey) && !e.altKey) {
      if (e.code==='KeyK' && (allowed||viewId)) {e.preventDefault();showCommands();}
      if (e.shiftKey && e.code==='KeyF' && browserId) {e.preventDefault();send('/files');}
      if (e.code==='KeyS' && e.target===field) {e.preventDefault();save();}
    }
  }

  // A ready event can beat the reply POST. Open the picker for that
  // question once it can accept changes, never as a read-only task view.
  let pendingPicker;
  $effect(()=>{
    if(allowed && pendingPicker===question.id){
      pendingPicker=0;
      projectMemory();
    }
    if (!allowed && !viewId) find('.commands,.utilities')?.close();
    if (!online || general || (question && !ready)) find('.explorer,.agenda')?.close();
    const waiting=question && !ready;
    document.title=waiting?'● Нужен ответ · ZeroAgent':'ZeroAgent';
    if(waiting && !busy){
      sheet('answer');
      menu=false;
      if(question.hold && document.activeElement===field)return;
      const target=question.kind==='confirm'||choices?.previews?find('#prompt'):find('#answer');
      target?.focus({preventScroll:true});
    }
  });

  const buffers=new Map();
  let other=$state({}),positions=[];
  let storage=$state.raw(), restoreAt, persist=$state(false), lost=$state(false), filesMissing=$state(false);
  let snapshotId=$state(0);
  $effect(()=>{
    if (persist && snapshotId && project && online)
      lost=!storage.save(project,general,snapshotId,draft,other.draft||'',drafts,!!file||!!other.file);
  });
  function hydrate(id){
    if (!restoreAt || id<restoreAt.cursor)return;
    const row=restoreAt;
    restoreAt=null;
    if(row.project!==project || row.general!==general)return;
    if(!draft)draft=row.draft;
    if(!other.draft)other.draft=row.other;
    filesMissing=!!row.attached;
    storage.merge(drafts,row.saved);
  }
  let loaded,opening=false,cursor=0,replay=0;
  function forget(key){
    storage?.clear(key);
    buffers.delete(key);
    drafts=drafts.filter(d=>(d.room||'')!==key);
  }
  function choose(key){
    if(reading||sending&&!opening)return;
    menu=false;
    if(key===room())return;
    const old=room();
    if(project)buffers.set(old,{draft,file,cursor,other,filesMissing});
    replay=cursor=buffers.get(key)?.cursor||0;
    selectRoom(key);
    selected=key;
    find('.threads')?.changed?.();
    feeds=[[],[]];positions=[];active=0;question=choices=latestPlan=stopRequest=null;
    session={};project=reply=reason=impact=error=liveMode='';
    showTree=general=correction=approval=acceptsInput=opening=sending=false;
    focusInput=followTail=true;
    history.select();
    draft=buffers.get(key)?.draft||'';file=buffers.get(key)?.file;
    filesMissing=!!buffers.get(key)?.filesMissing;
    other=buffers.get(key)?.other||{};
    buffers.delete(key);
    begin();
  }
  function shortcutPanel(topic,q){
    if(topic==='relay'||topic==='devices')panel('devices',q);
    else if(topic==='nodes')panel('settings',null);
    else if(topic==='permissions')panel('settings',navigate);
    else if(topic==='memory')projectMemory();
    else navigate(topic==='models'?'/model':'/schedule');
  }
  function begin() {
    if(!navigation){navLoaded.then(begin).catch(()=>connection='denied');return}
    snapshotId=0;restoreAt=null;
    connection='connecting';
    listen(receive, v=>{
      connection=v;
      if(v==='online'){
        joined=true;
        if(!storage){
          let scope=instance;
          try{scope||=sessionStorage.getItem('zeroagent.instance')}catch{}
          storage=navigation.draftStore(remote,scope,room);
          persist=storage.enabled();
        }
        if(!cursor)restoreAt=storage.read();
      }
      if(!remote&&v==='online'&&!loaded)loaded=loadModule('upgrade').then(start=>start(
        activeTree,()=>taskReady&&question.id,()=>reading||file||other.file||[...buffers.values()].some(b=>b.file||b.other?.file),
        ()=>storage.handoff(draft,drafts,other,buffers),saved=>{if(saved.room)choose(saved.room);restoreAt=null;for(const [k,v] of saved.buffers||[])buffers.set(k,v);draft=saved.draft;drafts=saved.drafts;other=saved.other||{}},
        text=>updateError=text,lock=>sending=lock
      )).catch(()=>{});
    },()=>loadModule('operatorAlerts').then(show=>show(activeTree)).catch(()=>{}),loadModule,()=>loadModule('devices').then(open=>open(null,activeTree,true,null,loadModule)));
  }
  if (paired) begin();
  async function login(e) {
    e.preventDefault();
    if (sending) return;
    sending=true; error='';
    try {await pair(code,loadModule); code=''; begin();}
    catch(e){error=e.message;}
    finally {sending=false;}
  }
  function receive(item) {
    let change;
    const {id,kind,text}=item;
    if(id){
      cursor=Math.max(cursor,id);
      if((!snapshotId || kind==='state') && (!restoreAt||id>=restoreAt.cursor))snapshotId=cursor;
    }
    if(kind==='closedRoom'){
      const old=room();
      reading=sending=false;
      const key=find('.threads')?.primary;
      choose(key&&key!==old?key:'');
      forget(old);
      return;
    }
    if(kind==='room'){if(opening)choose(text);return}
    if(kind==='reset_dialog'){
      feeds=[[],[]];positions=[];question=latestPlan=null;followTail=true;
      history.clear(room()+project,false);history.clear(room()+project,true);
      if(id>replay&&!restoreAt){forget(room());draft='';other={};file=null;filesMissing=false}
      return;
    }
    if(kind==='clear_chat'){feeds[1]=[];positions[1]=null;history.clear(room()+project,true);return}
    if (kind==='state') {
      const row=JSON.parse(text);
      if(import.meta.env.MODE!=='ru')row.entry=row.entry_en;
      if(project && row.project!==project){
        feeds=[[],[]];positions=[];
      }
      if (id>replay && project && (row.project!==project || row.general!==general)) {
        find('.explorer,.projects,.knowledge,.agenda')?.close();
        if(row.project!==project){
          if(draft.trim()&&drafts.length<20&&draft.length<=32768)drafts.push({project,general,text:draft,room:room()});
          other={};draft='';file=null;
        }else{
          const next=other;
          other={draft:/^\/(chat|back)$/.test(draft.trim())?'':draft,file};
          draft=next.draft||'';file=next.file;
          positions[+general]=followTail?null:stream?.scrollTop;
          const top=positions[+row.general];
          followTail=top==null;
          tick().then(()=>{if(stream&&general===row.general){if(followTail)follow();else stream.scrollTop=top}});
        }
      }
      general=row.general;
      project=row.project; session=row;
      history.select(room()+project,general);
    } else if (kind==='choices') choices=JSON.parse(text);
    else if (kind==='approval') {
      const meta=text.startsWith('{')?JSON.parse(text):{edit:text==='edit'};
      approval=meta.edit?'edit':true;
      liveMode=meta.mode||'';
    }
    else if (['ready','question','confirm','form'].includes(kind)) {
      item.hold=kind==='confirm' && field && (document.activeElement===field || !!draft);
      reply=''; question=item;
      if(kind==='ready'){
        opening=false;
        if(session.picker)pendingPicker=id;
        else if(focusInput)tick().then(()=>field?.focus());
      }
    } else if (kind==='running') {active=id; local=!!text; offline=false; acceptsInput=false; correction=false;stopRequest=null;showTree=false;}
    else if (kind==='memory_l0') offline=text || 'без чтения в этой задаче';
    else if (kind==='steer') { acceptsInput=true; liveMode=text; }
    else if (kind==='stopping' || kind==='stop_ack') {
      stopRequest=navigation.stopEvent(feed,active,stopRequest,id,kind,JSON.parse(text));
    }
    else if (kind==='calendar') feed.push(item);
    else if (kind==='brief') {
      const at=feed.findLastIndex(x=>x.run===active&&x.kind==='delta');
      if(active&&at>=0)feed.splice(at,0,{...item,origin:feed[at].origin});
    }
    else if(kind==='model_unavailable'){
      navigation.offline(feed,item,session.model);
    }
    else if (kind==='memory_session'||kind==='artifact') feed.push({...item,run:active});
    else if (kind==='tool') {
      feed.push({id,kind,tool:JSON.parse(text),run:active});
    } else if (kind==='result') {
      const r=JSON.parse(text);
      const row=feed.findLast(x=>x.run===active && x.tool?.key===r.key && x.tool?.run===r.run);
      if(row){row.result=r;change=row}
    } else if (kind==='plan') {
      sheet('plan');
      const plan=JSON.parse(text);
      latestPlan=id;
      feed.push({id,kind,plan,run:active,done:plan.items.filter(s=>s.status==='completed').length});
    }
    else if (kind==='queued') {
      const input=JSON.parse(text);
      history.record(input.text);
      feed.push({id,kind:'accepted',...input,run:active,
        pending:true,state:input.command?'Поправка в очереди':'В очереди'});
    } else if (kind==='corrected') {
      navigation.confirmCorrection(feed,active,id,JSON.parse(text));
    } else if (kind==='applied') {
      const row=feed.findLast(x=>x.pending && x.run===active && !x.command && x.seq===Number(text));
      if(row){
        row.pending=false;
        row.unknown=false;
        row.state='Добавлено в контекст';
      }
    } else if (kind==='ended') {
      navigation.finishRequests(feed,active);
      active=0;acceptsInput=false;
    }
    else {
      if (['accepted','gap','exit'].includes(kind)) {choices=null; approval=false; reason=''; reply='';}
      if (kind==='accepted') {
        if(item.recall)history.record(text.slice(0,item.recall));
        question=null; menu=false; error=''; impact='';
      }
      if (kind==='impact') impact=text;
      if (kind==='gap' || kind==='exit') {history.select();navigation.finishRequests(feed,active); acceptsInput=false;}
      if (kind==='gap') {question=null;active=0;impact='';}
      if (kind==='exit') {question=null; active=0; connection='exit';buffers.clear();}
      if(kind==='accepted'&&/^\/(chat|back)$/.test(text.trim()))return;
      const tail=feed.at(-1);
      if (kind==='delta' && tail?.kind==='delta' && tail.run===active) tail.text+=text;
      else if (kind==='note' && tail?.kind==='note' && tail.text.length<16000) tail.text+='\n'+text;
      else if (text) feed.push(kind==='delta'?{...item,run:active,origin:active && local && !general?project:''}:item);
    }
    if(restoreAt)hydrate(id);
    if (feed.length>1000) feed.splice(0,100);
    if(['tool','result','ended'].includes(kind))find('dialog.explorer')?.activity?.(change);
    if(kind==='accepted'||kind==='confirm'){
      followTail=true;
      tick().then(follow);
    }
  }
  function answerChoices(node){
    const data=choices;
    loadModule('answerChoices').then(render=>{
      if(node.isConnected)render(node,data,value=>{if(node.isConnected && choices===data)send(value)});
    }).catch(()=>node.textContent='Не удалось открыть сведения');
  }
  function uploads(node){
    let view;
    loadModule('uploads').then(m=>{
      if(node.isConnected)view=m.listen(node,loadModule,()=>taskReady&&question.id,()=>file,
        value=>{reading=value;if(!value)field?.focus()},v=>file=v,e=>error=e,()=>general);
    });
    return {update:()=>view?.draw(),destroy:()=>view?.close()};
  }
  const projectMemory=()=>panel('projectMemory',{session,field,feed,navigate});
  function navigate(cmd){
    if(!available(cmd))return;
    if(cmd==='/project draft')return panel('newProject',choose);
    if(cmd==='/memory session'){
      // Open on the user gesture, before any asynchronous validation.
      menu=false;
      const tab=window.open('about:blank','_blank');
      if(tab)tab.opener=null;
      return panel('sessionLink',tab);
    }
    if(!allowed){
      if(cmd==='/memory status')return projectMemory();
      if(cmd==='/journal')return panel('timeline');
      if(cmd==='/help'||cmd==='/schedule status')return panel('reference',cmd);
    }
    if(cmd==='/memory outbox')cmd='/memory queue';
    return send(cmd);
  }
  async function send(text,kind='reply',clear=false,attachment) {
    if (busy) return;
    if(ready&&clear&&text==='/projects'){draft='';return panel('projects',field)}
    if(!clear){
      if(text==='/resources'&&(ready||viewId))return panel('resources',viewId?()=>panel('settings',null):null);
      if(ready||viewId){
        if(text==='/memory project')return projectMemory();
        if(/^\/(projects?|skills|utilities)$/.test(text))return panel(text==='/project'?'projects':text.slice(1),field);
        if(/^\/schedule( calendar| history| preview)?$/.test(text))return panel('agenda',text);
        if(/^\/(stats|network|cost|inspect|evidence|progress)$/.test(text)||!allowed&&text==='/cost memory')return panel('taskDetails',text);
      }
    }
    if(kind==='reply'){
      const cmd=text.trim(), option=(ready||!clear&&viewId) && /^\/memory (setup|bind|queue|activity)$/.exec(cmd);
      if(option || (ready||!clear&&viewId)&&cmd==='/model' || browserId&&workspace(cmd)){
        if(clear)draft='';
        if(option)return panel('memory',option[1]);
        return cmd==='/model'?panel('models',navigate):panel('workspace',cmd.slice(1));
      }
    }
    const id=kind==='reply'||kind==='dismiss' ? question?.id : active;
    if (!id) return;
    error='';sending=kind;
    if(kind==='reply'&&(!ready||/^\/project\b/.test(text)))opening=true;
    const origin=room();
    try {
      if(clear&&kind!=='reply')await (await loadModule('delivery'))(act,origin,id,kind,text);
      else await act(id,kind,text,attachment,undefined,clear && kind==='reply' && text===draft);
      if(origin!==room())return;
      if(attachment){file=null;filesMissing=false}
      if (clear && draft===text) {draft='';correction=false;}
      focusInput=true;
    } catch(e) {if(origin===room())error=e.message;}
    finally {if(origin===room())sending=false;}
  }
  function reject() {
    send(approval && reason.trim() ? 'n '+reason.trim() : 'n');
  }
  function submit(e) {
    e.preventDefault();
    if(question?.kind==='confirm')return;
    if (canSubmit) {
      if(!general && session.bind && !/^[/@]/.test(draft.trim()))return projectMemory();
      if(file && /^[/@]/.test(draft.trim())){error='Файл можно приложить только к обычной задаче.';return;}
      send(draft.trim()?draft:'Опиши прикреплённые изображения.','reply',true,file?.map(({name,text,image})=>({name,text,image})));
    }
    else if (question && !ready) send(reply);
  }
  function enter(e) {
    if(e.currentTarget===field)draft=history.navigate(e)??draft;
    if (matchMedia('(pointer:coarse)').matches && !e.ctrlKey && !e.metaKey) return;
    if (e.key==='Enter' && !e.shiftKey && !e.isComposing && (taskReady || form || question?.kind==='question')) submit(e);
  }
</script>

<svelte:window onkeydown={shortcut}/>

{#snippet brand()}
  <div class="brand"><svg viewBox="0 0 32 32" width="31" height="31" aria-hidden="true"><rect width="32" height="32" rx="9" fill="currentColor"/><path d="M9 10h13l-12 12h13M10 15l-2 2m16-2-2 2" fill="none" stroke="white" stroke-width="2.6" stroke-linecap="round" stroke-linejoin="round"/></svg><span>ZeroAgent<small>v{document.documentElement.dataset.version}</small></span></div>
{/snippet}
{#if connection==='login' || connection==='denied' || connection==='occupied'}
  <link rel="stylesheet" href="/login.css"/>
  <main class="login">
    <section>
      {@render brand()}
      <zero-appearance></zero-appearance>
      <h1>Вход в проект</h1>
      {#if connection==='occupied'}
        <p>Проект уже открыт. Закройте другую вкладку и повторите вход.</p>
        <button class="primary" onclick={begin}>Вернуться в проект</button>
      {:else if hasLink && connection!=='denied'}
        <p>Введите 8 цифр с компьютера.</p>
        <form onsubmit={login}>
          <label for="pin">Одноразовый код</label>
          <input id="pin" inputmode="numeric" maxlength="8" autocomplete="one-time-code" bind:value={code} placeholder="00000000" required/>
          <button class="primary" disabled={sending || !/^\d{8}$/.test(code)}>Подключиться →</button>
        </form>
      {:else}
        <p>Откройте ссылку из терминала или запустите <code>bfg ui</code> ещё раз.</p>
      {/if}
      {#if error}<p role="alert">{error}</p>{/if}
    </section>
  </main>
{:else}
<div class="shell">
  <aside class:open={menu} {@attach node=>navigation?.trainingSwitch(node,loadModule,sheet)}>
    {@render brand()}
    <nav>
      <button data-guide="/chat" disabled={!taskReady} onclick={()=>send(general?'/back':'/chat')}><span aria-hidden="true">◎</span>{general?'К проекту':'Общий разговор'}</button>
      <button data-guide="timeline" disabled={!viewId} onclick={()=>panel('timeline')}><span aria-hidden="true">≡</span>Лента событий</button>
      <button data-guide="settings" disabled={!viewId} onclick={()=>panel('settings',navigate)}><span aria-hidden="true">⚙</span>Настройки</button>
      {#if remote}<a data-guide="relay" href="/">← Relay</a>{:else}<button data-guide="relay" disabled={!online} onclick={()=>panel('devices')}><span aria-hidden="true">⇄</span>Relay</button>{/if}
      <button data-guide="nodes" id="operators-panel" disabled={!viewId} onclick={()=>panel('settings',null)}><span aria-hidden="true">▣</span>Узлы</button>
      {#each groups as [group,items], i}
        <h3 {@attach n=>{if(joined&&i>1)navigation.fold(n,i)}}>{group}</h3>
        {#if !i && joined}<div class="catalog" {@attach node=>navigation.tree(node,activeTree,room,choose,()=>navigate('/project open'))}></div>{/if}
        {#if i===1 && joined}<div class="threads" {@attach node=>navigation.threads(node,activeTree,room,choose,forget,sheet)}></div>{/if}
        {#each items as [icon,label,command]}
          <button disabled={!available(command)} title={command} onclick={()=>navigate(command)}><span aria-hidden="true">{icon}</span>{label}</button>
        {/each}
      {/each}
    </nav>
    <zero-appearance></zero-appearance>
    <button class="help" disabled={!available('/help')} onclick={()=>navigate('/help')}>?　Все команды</button>
  </aside>
  {#if menu}<button class="veil" aria-label="Закрыть меню" onclick={()=>menu=false}></button>{/if}
  <main class="workspace">
    <div>
    <header>
      <button class="toggle" aria-label="Меню" onclick={()=>menu=!menu}>☰</button>
      {#if general}<button onclick={()=>panel('peers')}>Узлы с моделями</button>
      {:else}<button aria-label="Открыть список узлов" disabled={!viewId} onclick={()=>panel('settings',null)}>Узлы</button>{/if}
      <button class="path" title={general?'Проекты':project+' · Файлы (Ctrl+Shift+F)'} disabled={general?!allowed:!browserId||busy} onclick={()=>send(general?'/projects':'/files')}><span>{general?'Проекты':'Проект'}</span><strong>{general?'Общий разговор':folder || '…'}</strong></button>
      <button class="shortcut" aria-label="Палитра команд" title="Палитра команд (Ctrl+K)" disabled={!viewId&&!allowed} onclick={showCommands}>⌕ <kbd>Ctrl K</kbd></button>
      <button class="upgrade" title="Обновление" hidden></button>
      <div class="badge" class:offline={!online||!!unavailable&&!unavailable.resolved} class:waiting={question && !ready}><i></i>{status}</div>
    </header>
    {#if !remote}<div id="relay-codes" role="status"></div>{/if}
    {#if updateError}
      <div class="updateError" role="alert">{updateError}<button aria-label="Закрыть" onclick={()=>updateError=''}>×</button></div>
    {/if}
    </div>
    <section class="stream" bind:this={stream} aria-label="Диалог"
        onscroll={scrolled}>
      {#if general && !feed.length && ready}
        <div class="welcome"><h1>Общий разговор</h1><p>Без доступа к проекту, памяти и узлам. Можно прикреплять файлы и искать в интернете, если включён веб-поиск.</p></div>
      {:else if feed.length===0 && ready}
        <div class="welcome">
          <div class="eyebrow">РАБОЧАЯ ПАПКА</div>
          <h1>{folder}</h1>
          <p>{project}</p>
          <div class="starters">
            {#each navigation?.starters??[] as [label,example]}
              <button onclick={()=>{draft=example;field?.focus()}}>{label}<span>↘</span></button>
            {/each}
          </div>
        </div>
      {/if}
      <div bind:this={messages}>
        {#each feeds as rows,index}
          {#if rows.length}
          <div class:feed={index===+general} hidden={index!==+general}>
          {#each rows as item (item.id)}
            <article class={item.kind}>
              {#if item.kind==='delta'}
                <strong {@attach node=>navigation.copyReply(node,()=>item.text)}>ZeroAgent</strong>
                <div {@attach node=>renderItem(node,item)}></div>
              {:else if item.kind==='model_unavailable'}
                <div {@attach n=>navigation.failedModel(n,item,unavailable&&index===+general&&item===unavailable,!allowed,!!draft,()=>navigate('/model'),()=>{draft=item.retry;field?.focus()},activeTree,question?.id)}></div>
              {:else if item.kind==='component'&&navigation}
                <button disabled={!online} {@attach n=>navigation.component(n,item.text,shortcutPanel,remote)}></button>
              {:else if item.kind==='artifact'&&navigation}
                <div {@attach n=>navigation.result(n,item,()=>browserId,activeTree,loadModule,()=>feed)}></div>
              {:else if item.kind==='memory_session'}
                <div {@attach node=>renderItem(node,item)}></div>
              {:else if item.kind==='calendar'||item.kind==='brief'}
                <details {@attach node=>renderItem(node,item)}></details>
              {:else if item.stop||item.tool}
                <details {@attach node=>navigation.receipt(node,item)}></details>
              {:else if item.plan}
                <details open>
                  <summary>План · версия #{item.plan.version} · {item.done}/{item.plan.items.length}</summary>
                  <div {@attach node=>navigation.planInfo(node,item.plan)}></div>
                  <ol>
                    {#each item.plan.items as step}
                      <li class:current={step.status==='in_progress'}>
                        {#if step.phase}<strong class="phase">{step.phase}</strong>{/if}
                        <span>{step.status==='completed'?'Выполнено':step.status==='in_progress'?'В работе':'Ожидает'}</span> · {step.step}
                        {#if step.revisable && active && steering && item.run===active && latestPlan===item.id}
                          {@const replace=draft.trim()&&!/[«»\r\n]/.test(draft+step.step)}
                          <button disabled={!!draft && !replace || sending || !!question} onclick={()=>reviseStep(step.step)}>{replace?'Заменить шаг':'Подготовить отмену шага'}</button>
                        {/if}
                      </li>
                    {/each}
                  </ol>
                  <details class="checksum"><summary>SHA-256</summary><small>SHA-256 {item.plan.hash}</small></details>
                  <button disabled={!viewId} onclick={()=>panel('evidence',item.plan.run)}>Проверки запуска</button>
                </details>
              {:else}
                <div>{item.text}</div>
              {/if}
              {#if item.state && !item.stop}<small class:failed={item.unknown || item.rejected}>{item.state}</small>{/if}
              {#if item.command}
                <div class="receipt">{item.mode==='interrupt'?'Сразу · ':item.mode==='queue'?'В очередь · ':''}Команда {item.command}</div>
              {/if}
            </article>
          {/each}
          </div>
          {/if}
        {/each}
      </div>
    </section>
    <footer>
      {#if error}<p role="alert">{error}</p>{/if}
      {#if active}
        {#if showTree && online}
          {#await treeView() then module}
            {#key active}<module.default id={active} disabled={busy || !!stopping}/>{/key}
          {:catch}<p>Не удалось открыть сведения</p>{/await}
        {/if}
        <div class="controls" class:stopping={!!stopping||sending==='cancel'||sending==='pause'}><span role="status">{sending==='cancel'?'Отправка отмены…':sending==='pause'?'Отправка паузы…':stopping==='cancel'?'Отмена запрошена':stopping==='pause'?'Пауза запрошена':'Выполняется задача'}</span>
          <button disabled={!online} aria-expanded={showTree && online} onclick={()=>showTree=!showTree}>Агенты</button>
          <button title="Пауза (Esc)" disabled={busy || !!stopping} onclick={()=>send('','pause')}>Пауза</button>
          <button disabled={busy || stopping==='cancel'} onclick={()=>send('','cancel')}>Отменить</button>
        </div>
      {/if}
      {#if question && !ready}
        <form class="answer" class:warning={!!impact} aria-labelledby="prompt" onsubmit={submit}>
          <strong role="alert" id="prompt" tabindex="-1">{promptTitle}{question.since?' · '+navigation.waitTime(question.since):''}</strong>
          {#key question.id}
          <div class="request">
          {#if impact}
            <strong>Последствия команды</strong>
            <p class="details">{impact}</p>
          {/if}
          <label id="request" for="answer">{question.text}</label>
          {#if choices}
            <fieldset class="choices" aria-label="Варианты ответа" disabled={blockApproval} use:answerChoices></fieldset>
          {/if}
          </div>
          {/key}
          {#if question.kind==='confirm'}
            {#if approval}
              <input id="answer" aria-label="Причина отказа" placeholder="Причина отказа (необязательно)" maxlength="1024" autocomplete="off" disabled={busy} bind:value={reason}/>
            {/if}
            <div class="buttons">
              <button aria-describedby="request" type="button" disabled={busy} onclick={reject}>{impact?'Отмена (N)':'Нет (N)'}</button>
              {#if approval==='edit'}
                <button type="button" disabled={blockApproval} onclick={()=>send('/rule')}>Создать правило</button>
              {/if}
              <button type="button" class="primary" disabled={blockApproval} onclick={()=>send('y')}>{impact?'Продолжить (y)':approval==='edit'?'Один раз (y)':'Да (y)'}</button>
            </div>
          {:else}
            <div class="buttons">
              <textarea id="answer" autocomplete="off" disabled={busy} bind:value={reply} onkeydown={enter}></textarea>
              {#if form}<button type="button" disabled={busy} onclick={()=>send('','dismiss')}>Отмена (Esc)</button>{/if}
              <button class="primary" disabled={busy}>Ответить</button>
            </div>
          {/if}
        </form>
      {/if}
      {#if connection!=='exit' && (!question || ready || question.hold)}
        {#if saved.length && !question?.hold}
          <div class="drafts" aria-label="Черновики диалога">
            {#each saved as item}
              <div><button type="button" disabled={sending || !!file || reading} title={draft.trim()?'Обменять с черновиком':'Открыть черновик'} onclick={()=>restore(item)}>{item.text}</button><button type="button" aria-label="Удалить черновик" onclick={()=>drafts=drafts.filter(d=>d!==item)}>×</button></div>
            {/each}
          </div>
        {/if}
        {#if lost||filesMissing}<div role="status">{navigation?.draftWarning(lost)}</div>{/if}
        <form class="composer" use:uploads={file} onsubmit={submit}>
          <div class="attachments"></div>
          <textarea aria-label="Задача" rows="3" bind:this={field} bind:value={draft} oninput={()=>history?.reset()} onkeydown={enter} placeholder={file?'Что сделать с файлом?':allowed?'Опишите задачу или введите /help':steering?'Уточните текущую задачу…':'Черновик без отправки'}></textarea>
          <div class="tools" class:steering={active && steering}>
            {#key active}
              {#if !general && (!active || steering && liveMode)}
                <span class="mode"><select aria-label="Режим работы" use:modeSelect={(active||approval)&&liveMode?liveMode:session.mode} disabled={active?busy:!allowed}></select></span>
              {/if}
            {/key}
            {#if active && steering}
            <label title="Попросить агента пересмотреть весь план с учётом этого сообщения">
              <input type="checkbox" disabled={sending} bind:checked={correction}/>Поправка к плану
            </label>
            <button type="button" disabled={!canSteer} title="Добавить на следующем шаге" onclick={()=>send(draft,correction?'correct':'queue',true)}>В очередь</button>
            <button type="button" class="primary" disabled={!canSteer} title="Прервать текущий ответ и передать сообщение" onclick={()=>send(draft,correction?'correct_now':'interrupt',true)}>{correction?'Поправить сейчас':'Уточнить сейчас'}</button>
            {:else}
            {#if general}<button type="button" disabled={!allowed} onclick={()=>send('/back')}>К проекту</button>{/if}
            <button class="model" type="button" title="Выбрать модель" disabled={!available('/model')} onclick={()=>navigate('/model')}>{session.model || 'Модель'}</button>
              <button class="attach upload" type="button" aria-label="Прикрепить файл" disabled={!taskReady || file?.length===4}>
                <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" aria-hidden="true"><path d="M20 11 11 20a6 6 0 0 1-8-9l9-9a4 4 0 0 1 6 6L9 17a2 2 0 0 1-3-3l8-8"/></svg>
              </button>
            <button class="attach" type="button" title="Диктовка" aria-label="Диктовка" disabled={!allowed} onclick={()=>panel('dictation',id=>allowed&&question?.id===id&&field)}>
              <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" aria-hidden="true"><path d="M9 5a3 3 0 0 1 6 0v6a3 3 0 0 1-6 0zM5 11a7 7 0 0 0 14 0M12 18v4"/></svg>
            </button>
            <button class="save" type="button" title="Отложить текст (Ctrl+S)" aria-label="Сохранить черновик" disabled={!canSave} onclick={save}>＋<span> Черновик</span></button>
            <button aria-label="Отправить" class="primary submit" disabled={!canSubmit}>↑</button>
            {/if}
          </div>
        </form>
      {/if}
      <div class="info"><button disabled={!allowed&&!viewId} onclick={()=>!allowed?projectMemory():panel(general?'knowledge':'memory',general?field:session.bind?'bind':'setup')}>{general?'Общие знания':'Память · '+(active && offline?offline:(import.meta.env.MODE==='ru'?session.memory:session.memory_en) || '…')}</button><button {@attach n=>navigation?.draftSettings(n,storage,persist,drafts.length,remote,()=>{persist=storage.toggle(!persist);lost=false})}></button></div>
    </footer>
  </main>
</div>
{/if}
