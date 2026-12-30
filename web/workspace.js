// Project views share a modal and follow the current session event.
function add(parent,tag,text='',cls=''){
  const node=document.createElement(tag);
  node.className=cls;
  node.textContent=text;
  parent.append(node);
  return node;
}
function button(parent,text,title,action,cls=''){
  const node=add(parent,'button',text,cls);
  node.type='button';
  if(title){node.ariaLabel=title;node.title=title}
  node.onclick=action;
  return node;
}
const css=add(document.head,'link');
css.rel='stylesheet';
css.href='./workspace.css';

const collator=new Intl.Collator('ru',{numeric:true,sensitivity:'base'});
const date=new Intl.DateTimeFormat('ru',{dateStyle:'short',timeStyle:'short'});
const time=ts=>ts?date.format(ts):'';
const join=(dir,name)=>dir?dir+'/'+name:name;
const up=path=>path.split('/').slice(0,-1).join('/');
const db=name=>/\.(sqlite3?|db3?)$/i.test(name);
const image=name=>/\.(png|jpe?g|gif|webp|bmp)$/i.test(name);
const movie=name=>/\.(mp4|m4v|webm|mov|ogv)$/i.test(name);
const instruction=name=>/^(agents|claude|skill)\.md$/i.test(name);
function gitLabel(code){
  if(code==='??')return 'Новый';
  if(code.includes('U')||['AA','DD'].includes(code))return 'Конфликт';
  if(code[0]===' ')return 'Изменён';
  return code[1]===' '?'В индексе':'Индекс и правки';
}
function size(n){
  let i=0;
  while(n>=1024 && i<4){i++;n/=1024}
  return +n.toFixed(1)+' '+['Б','КиБ','МиБ','ГиБ','ТиБ'][i];
}
function mark(parent,row){
  const kind=row.dir?'folder':image(row.name)?'picture':movie(row.name)?'movie':db(row.name)?'db':'doc';
  const label={folder:'',picture:'IMG',movie:'▶',db:'DB',doc:row.name.includes('.')?row.name.split('.').pop().slice(0,4).toUpperCase():'TXT'};
  const node=add(parent,'span',label[kind],'fx-icon '+kind);
  node.ariaHidden='true';
  return node;
}
function filter(parent,label){
  const input=add(parent,'input');
  input.type='search';
  input.autocomplete='off';
  input.placeholder=label;
  input.ariaLabel=label;
  return input;
}

window.workspace=(currentId,request,view,act,loadModule,attach,activity)=>{
  if(document.querySelector('dialog[open]'))return;
  const dialog=add(document.body,'dialog','','explorer');
  dialog.ariaLabel='Проект';
  const top=add(dialog,'div','','fx-top');
  const tabs=add(top,'div','','fx-tabs');
  const labels={files:'Файлы',results:'Результаты',checkpoints:'Контрольные точки',checks:'Команды',migrations:'База данных'};
  for(const [key,label] of Object.entries(labels)){
    const tab=button(tabs,label,'',()=>show(key));
    tab.dataset.tab=key;
  }
  button(top,'×','Закрыть окно (Esc)',()=>dialog.close(),'fx-close');
  const body=add(dialog,'div','','fx-body');
  // Only decorate items already listed by the trusted reader. A tool event
  // never causes a file request and cannot add paths to the project tree.
  const notice=add(dialog,'div','','fx-count');
  notice.hidden=true;
  notice.setAttribute('role','status');
  let marked=[];
  const stale=new Set();
  function outdated(item){
    item.querySelector('.fx-time').textContent='';
    item.querySelector('.fx-size').textContent='Изменён';
  }
  dialog.activity=change=>{
    for(const node of marked){
      node.classList.remove('fx-notice');
      node.querySelector('.fx-access')?.remove();
    }
    marked=[];
    notice.replaceChildren();
    notice.hidden=true;
    const [run,feed,root]=activity();
    if(!run || view!=='files' || !main?.isConnected)return;
    const base=root.replaceAll('\\','/').replace(/\/?$/,'/');
    const pending=[],recent=[];
    for(let i=feed.length-1;i>=0;i--){
      const {tool,result,unknown,run:id}=feed[i];
      if(id!==run||!tool?.detail||unknown||!['read','edit','write'].includes(tool.name))continue;
      const read=tool.name==='read';
      let path=tool.detail.replaceAll('\\','/').replace(/^\.\//,'');
      if(path.startsWith(base))path=path.slice(base.length);
      const external=/^(?:[a-z]:|\/)|(?:^|\/)\.\.(?:\/|$)/i.test(path);
      if(change===feed[i] && !external && !read && !result.error){
        stale.add(path);
        if(selected && join(folder,selected.name)===path){
          const meta=main.querySelector('.fx-head p');
          if(meta)meta.textContent='Файл изменён · обновите просмотр';
        }else if(listing?.isConnected){
          const item=[...listing.children].find(el=>el.title && join(folder,el.title)===path);
          if(item)outdated(item);
        }
      }
      const label=result?(result.error?'Ошибка':read?'Прочитан':'Записан'):read?'Чтение':'Запись';
      const entry={path,external,label};
      if(!result)pending.push(entry);
      else if(!recent.length)recent.push(entry);
      if(pending.length>=4 && !change)break;
    }
    for(const {path,external,label} of pending.length?pending.slice(0,4):recent){
      let target;
      if(!external){
        const name=folder?path.startsWith(folder+'/')?path.slice(folder.length+1):'':path;
        if(selected && name===selected.name)target=main.querySelector('.fx-head');
        if(!selected && name && listing?.isConnected)target=[...listing.children].find(el=>el.title && el.title===name.split('/')[0]);
        if(!target)continue;
        target.classList.add('fx-notice');
        if(!selected)add(target.querySelector('.fx-filename'),'small',label,'fx-tag fx-access');
        marked.push(target);
      }
      notice.hidden=false;
      add(notice,'span',label+' · '+(external?'Вне проекта':target.title||selected.name),'fx-tag');
    }
  };
  let session,observer,gitRequest,selected,treePane,main,listing,search,findButton,scroll=0;
  let folder='',query='',database='',picking=false,project='Проект';
  let sorting=0,results=[],siblings=[],related=null,rememberGit=false;
  const cache=new Map(),expanded=new Set(['']),urls=new Set();
  const fetchData=(action,path='',signal=session.signal,reference)=>request({id:currentId(),action,path,reference},signal,'workspace');
  function release(filtering=false){
    if(!filtering)gitRequest?.abort();
    session?.abort();
    observer?.disconnect();
    for(const url of urls)URL.revokeObjectURL(url);
    urls.clear();
    dialog.querySelector('video')?.pause();
  }
  function url(data){
    const src=URL.createObjectURL(data);
    urls.add(src);
    return src;
  }
  function reset(){
    release();
    session=new AbortController();
    body.replaceChildren();
    notice.hidden=true;
    treePane=main=search=listing=null;
  }
  function message(parent,text){
    const el=add(parent,'p',text,'fx-empty');
    el.setAttribute('role','status');
    return el;
  }
  function failure(data){
    reset();
    if(data?.untrusted){
      const box=add(body,'div','','fx-card');
      add(box,'h2','Проверьте доверие к проекту');
      add(box,'p','Для просмотра локальных файлов и снимков подтвердите доверие к текущему каталогу.');
      if(!act)return message(box,'Дождитесь завершения задачи, чтобы изменить доверие.');
      button(box,'Проверить доверие','',async()=>{
        try{await act(currentId(),'reply','/trust');dialog.close()}
        catch{message(box,'Состояние изменилось. Откройте окно заново.')}
      },'primary');
    }else{
      message(body,'Не удалось получить данные. Проверьте соединение и доступ к проекту.');
      button(body,'Обновить','',()=>show(view),'fx-retry');
    }
  }
  async function load(action,path=''){
    const signal=session.signal;
    try{
      const data=await fetchData(action,path,signal);
      if(!dialog.open || signal.aborted)return;
      if(data.untrusted)failure(data);
      else return data;
    }catch{if(!signal.aborted)failure()}
  }
  function show(key,change=null){
    const target=key?.path?key:null;
    if(target)key='files';
    reset();
    const previous=related;
    related=change;
    selected=null;
    view=key;
    for(const tab of tabs.children)tab.setAttribute('aria-pressed',String(tab.dataset.tab===(view==='outside'?'files':view)));
    if(view==='files' && previous)return preview(previous.row,true);
    if(target)return browse(up(target.path),null,target);
    if(view==='files')return browse(folder);
    if(view==='results'){
      const {signal}=session;
      return loadModule(view).then(m=>signal.aborted||m.library(body,{current:currentId,request,load:loadModule,signal}),()=>signal.aborted||failure());
    }
    picking=false;
    if(view!=='migrations')return records();
    migrations();
  }
  function drawTree(focus){
    const offset=treePane.scrollTop;
    treePane.replaceChildren();
    add(treePane,'h3','Каталоги');
    function branch(parent,path,name){
      const line=add(parent,'div','','fx-branch');
      const open=expanded.has(path);
      const toggle=button(line,open?'▾':'▸',(open?'Свернуть ':'Раскрыть ')+name,async()=>{
        if(open)expanded.delete(path);
        else {
          if(!cache.has(path)){
            toggle.disabled=true;
            const data=await load('list',path);
            if(!data)return;
            if(!data.entries){toggle.disabled=false;toggle.title='Каталог недоступен';return}
            remember(path,data);
          }
          expanded.add(path);
        }
        drawTree(line.contains(document.activeElement)?path:null);
      });
      toggle.setAttribute('aria-expanded',String(open));
      const child=button(line,'',name,()=>browse(path),'fx-name');
      if(path===focus)child.focus({preventScroll:true});
      mark(child,{dir:true,name});
      add(child,'span',name);
      if(path===folder)child.setAttribute('aria-current','location');
      // Direct jumps can visit a descendant before any of its parents were listed.
      // Show that branch immediately. Expanding it again reads the full directory.
      const prefix=path?path+'/':'';
      const next=folder.startsWith(prefix)&&folder.slice(prefix.length).split('/')[0];
      let dirs=cache.get(path);
      if(next&&!dirs?.some(row=>row.name===next))dirs=[...(dirs||[]),{name:next}];
      if(dirs && !dirs.length)toggle.disabled=true;
      if(!open || !dirs?.length)return;
      const group=add(parent,'div','','fx-group');
      for(const row of dirs)branch(group,join(path,row.name),row.name);
    }
    if(!picking)button(treePane,'↗ Вне проекта','Вне проекта',()=>show('outside'),'fx-link');
    branch(treePane,'',project);
    treePane.scrollTop=offset;
  }
  function remember(path,data){
    data.entries.sort((a,b)=>Number(b.dir)-Number(a.dir)||collator.compare(a.name,b.name));
    cache.set(path,data.entries.filter(row=>row.dir));
  }
  function frame(){
    const grid=add(body,'div','','fx-grid');
    treePane=add(grid,'div','','fx-tree');
    treePane.setAttribute('aria-label','Каталоги');
    main=add(grid,'div','','fx-main');
    const bar=add(main,'div','','fx-bar');
    const back=button(bar,selected?'←':'↑',selected?'Вернуться к списку':'На уровень выше',goBack);
    back.disabled=!folder&&!selected;
    if(selected)back.focus({preventScroll:true});
    const crumbs=add(bar,'div','','fx-crumbs');
    button(crumbs,project,'',()=>browse(''));
    let path='';
    if(folder)for(const part of folder.split('/')){
      const here=path=join(path,part);
      add(crumbs,'span','/');
      button(crumbs,part,'',()=>browse(here));
    }
    if(!selected){
      button(bar,'↻','Обновить каталог',()=>{cache.delete(folder);browse(folder)},'fx-refresh');
      findButton=!picking && button(bar,'⌕','Найти файл во всём проекте',async()=>{
        try{
          const find=await loadModule('finder');
          if(dialog.open && bar.isConnected)find(dialog,add,fetchData,query,path=>{
            query='';scroll=0;rememberGit=false;browse(up(path),null,{path});
          },failure);
        }catch{message(main,'Поиск недоступен')}
      });
      search=filter(bar,'Найти в папке');
      search.value=query;
    }
    drawTree();
    requestAnimationFrame(()=>{
      crumbs.scrollLeft=crumbs.scrollWidth;
      grid.querySelector('[aria-current]')?.scrollIntoView({block:'nearest'});
    });
  }
  // Fetch only thumbnails in view. Dispose of both the request and its URL on scroll.
  function thumbnails(){
    const owner=session.signal;
    const active=new Map();
    const seen=new Set();
    function pump(){
      while(seen.size && active.size<3){
        const node=seen.values().next().value;
        seen.delete(node);
        const wave=new AbortController();
        const signal=AbortSignal.any([wave.signal,owner]);
        if(signal.aborted||!node.isConnected)continue;
        active.set(node,wave);
        fetchData('thumbnail',node.dataset.path,signal).then(data=>{
          if(signal.aborted||!node.isConnected||!(data instanceof Blob))return;
          const img=add(node,'img');
          img.alt='';
          img.onerror=()=>img.remove();
          img.src=url(data);
        }).catch(()=>{}).finally(()=>{
          if(active.get(node)===wave)active.delete(node);
          pump();
        });
      }
    }
    observer=new IntersectionObserver(items=>{
      for(const {target,isIntersecting} of items){
        if(isIntersecting){
          if(!target.firstElementChild)seen.add(target);
        }else{
          seen.delete(target);
          active.get(target)?.abort();
          const img=target.firstElementChild;
          if(img){URL.revokeObjectURL(img.src);urls.delete(img.src);img.remove()}
        }
      }
      pump();
    },{root:listing});
  }
  // Keep the listing state only along the current path, for Up and Alt+Left.
  const trail=new Map();
  async function browse(path,focusName,target){
    const same=path===folder;
    if(!same){
      const previous=focusName&&trail.get(path);
      query=previous?.query||'';
      scroll=previous?.scroll||0;
      rememberGit=!!previous?.rememberGit;
      for(const key of trail.keys())if(key===path||!path.startsWith(key?key+'/':''))trail.delete(key);
    }
    const treeScroll=treePane?.scrollTop||0;
    reset();
    selected=null;
    const pending=message(body,'Читаю каталог…');
    const data=await load('list',path);
    if(!data)return;
    pending.remove();
    if(!data.entries){
      message(body,'Каталог недоступен. Возможно, его переместили.');
      if(path)button(body,'К родительской папке','',()=>browse(up(path)),'fx-retry');
      return;
    }
    folder=path;
    project=data.project;
    remember(path,data);
    for(let p=path;p;p=up(p))expanded.add(p);
    expanded.add('');
    frame();
    treePane.scrollTop=treeScroll;
    if(picking){
      const hint=add(main,'div','','fx-hint');
      add(hint,'span','Выберите файл SQLite');
      button(hint,'Отмена','',()=>show('migrations'));
    }
    listing=add(main,'div','','fx-list');
    const count=add(main,'div','','fx-count');
    let statuses,changedOnly=false;
    const summary=add(count,'span');
    const order=add(count,'select');
    order.setAttribute('aria-label','Сортировка файлов');
    for(const label of ['По имени','Сначала новые','Сначала старые','Сначала крупные','Сначала мелкие'])order.add(new Option(label));
    order.selectedIndex=sorting;
    order.onchange=()=>{
      sorting=order.selectedIndex;
      if(!listing.querySelector('.fx-row'))return;
      const nodes=new Map(results.map((row,i)=>[row,listing.children[i]]));
      sort();
      listing.replaceChildren(...results.map(row=>nodes.get(row)));
      listing.scrollTop=scroll=0;
    };
    if(!picking)button(count,'Отчёты','',async()=>{
      try{
        const open=await loadModule('fileStudies');
        if(count.isConnected)open({dialog,add,button,message,time,fetchData,loadModule,request});
      }catch{message(count,'Отчёты недоступны')}
    });
    if(!picking)button(count,'Вне проекта','',()=>show('outside'),'fx-outside');
    function annotate(name,row){
      const code=statuses?.get(row.name);
      row.changed=code?.includes('M')&&!code.includes('A');
      if(code&&!row.dir)add(name,'small',gitLabel(code),'fx-tag fx-git').title='Git · '+code;
    }
    function sort(){
      const needle=query.trim().toLowerCase();
      results=data.entries.filter(row=>(!changedOnly||statuses.has(row.name))&&row.name.toLowerCase().includes(needle));
      listing.classList.toggle('fx-dated',sorting===1||sorting===2);
      // A stable sort keeps folders first and ties in natural filename order.
      if(sorting){
        const key=sorting<3?'modified':'size';
        results.sort((a,b)=>a.dir||b.dir?0:((a[key]||0)-(b[key]||0))*(sorting%2?-1:1));
      }
      siblings=results.filter(row=>!row.dir);
      return needle;
    }
    function rows(){
      observer?.disconnect();
      listing.replaceChildren();
      thumbnails();
      const needle=sort();
      for(const row of results){
        const path=join(folder,row.name);
        const item=button(listing,'',row.name,()=>{
          scroll=listing.scrollTop;
          if(row.dir){
            trail.set(folder,{query,scroll,rememberGit});
            browse(path);
          }
          else if(picking){database=path;show('migrations')}
          else preview(row);
        },'fx-row');
        const icon=mark(item,row);
        if(!row.dir && image(row.name) && row.size<=4*1024*1024){
          icon.dataset.path=path;
          observer.observe(icon);
        }
        const name=add(item,'span',row.name,'fx-filename');
        if(!row.dir && instruction(row.name))add(name,'small','Инструкции','fx-tag');
        annotate(name,row);
        add(item,'span',time(row.modified),'fx-time');
        add(item,'span',row.dir?'›':size(row.size),'fx-size');
        if(stale.has(path))outdated(item);
        if(focusName===row.name){item.focus({preventScroll:true});focusName=null}
      }
      if(!results.length){
        message(listing,needle?'В папке нет совпадений':'Здесь нет доступных файлов');
        if(needle&&findButton)button(listing,'Искать во всём проекте','',()=>findButton.click(),'fx-retry');
      }
      summary.textContent='Папки · '+(results.length-siblings.length)+'     Файлы · '+siblings.length+
        (data.truncated?'     Показаны первые 4 096 элементов':'')+'     Esc · назад';
      dialog.activity();
    }
    search.oninput=()=>{
      query=search.value;scroll=0;
      release(true);session=new AbortController();
      rows();listing.scrollTop=0;
    };
    search.onkeydown=e=>{
      if(e.key==='Enter'&&e.ctrlKey&&findButton&&!e.isComposing){e.preventDefault();findButton.click();return}
      if(e.key==='Enter'&&!e.isComposing){e.preventDefault();listing.querySelector('button')?.click()}
      if(e.key==='ArrowDown'){e.preventDefault();listing.querySelector('button')?.focus()}
    };
    const restoring=data.git&&!picking&&rememberGit;
    if(restoring)message(listing,'Проверяю изменения Git…');
    else rows();
    if(target){
      const file=siblings.find(row=>join(folder,row.name)===target.path);
      if(file)return preview(file,false,target.line);
      summary.textContent='Файл недоступен в этом каталоге · '+target.path.split('/').pop();
    }
    if(data.git&&!picking){
      gitRequest=new AbortController();
      const signal=gitRequest.signal;
      const toggle=button(count,'Git…','',()=>{
        rememberGit=changedOnly=!changedOnly;
        toggle.setAttribute('aria-pressed',String(changedOnly));
        release(true);session=new AbortController();
        rows();listing.scrollTop=0;
      });
      toggle.disabled=true;
      toggle.title='Показать только файлы с изменениями в этой папке';
      fetchData('status',path,signal).catch(()=>null).then(data=>{
        if(signal.aborted||!count.isConnected)return;
        if(data?.untrusted)return failure(data);
        if(!data?.statuses){
          toggle.textContent='Git недоступен';toggle.removeAttribute('title');
          if(restoring){rememberGit=false;refresh()}
          return;
        }
        statuses=new Map(data.statuses);
        toggle.textContent='Изменения Git · '+statuses.size;
        toggle.disabled=!statuses.size;
        if(restoring){
          rememberGit=changedOnly=!!statuses.size;
          refresh();
        }else listing.querySelectorAll('.fx-filename').forEach((el,i)=>annotate(el,results[i]));
        toggle.setAttribute('aria-pressed',String(changedOnly));
      });
    }
    function refresh(){
      release(true);session=new AbortController();
      rows();listing.scrollTop=scroll;
      if(listing.contains(document.activeElement))document.activeElement.scrollIntoView({block:'nearest'});
    }
    listing.scrollTop=scroll;
    if(listing.contains(document.activeElement))document.activeElement.scrollIntoView({block:'nearest'});
    if(!focusName && !listing.contains(document.activeElement)&&matchMedia('(pointer:fine)').matches)search.focus();
  }
  function move(delta){
    const next=siblings[siblings.indexOf(selected)+delta];
    if(next)preview(next);
  }
  async function history(parent,path,reopen,head){
    const host=add(parent,'div','','fx-relations');
    try{
      const init=await loadModule('fileHistory');
      if(!host.isConnected)return;
      init({dialog,parent:host,path,reopen,add,button,message,load,loadModule,time,fetchData,request,act,currentId,head,
        snap:item=>show('checkpoints',{row:selected,seq:item.seq,snapshot:item.snapshot})});
    }catch{message(host,'История недоступна')}
  }
  async function preview(row,reopen=false,line=0){
    const treeScroll=treePane?.scrollTop||0;
    reset();
    selected=row;
    const path=join(folder,row.name);
    if(stale.delete(path)){
      const data=await load('list',folder);
      if(!data)return;
      const fresh=data.entries?.find(r=>!r.dir && r.name===row.name);
      if(!fresh)return browse(folder);
      Object.assign(row,fresh);
    }
    frame();
    treePane.scrollTop=treeScroll;
    const head=add(main,'div','','fx-head');
    const meta=add(head,'div');
    add(meta,'h2',row.name);
    add(meta,'p',[size(row.size),time(row.modified),instruction(row.name)&&'Инструкции',line&&'Строка '+line].filter(Boolean).join(' · '));
    const download=button(head,'↓','Скачать файл',async()=>{
      const signal=session.signal;
      download.disabled=true;
      downloadNote?.remove();
      try{
        const blob=await fetchData('download',path,signal);
        if(signal.aborted||currentId()!==id)return;
        if(blob.limit){downloadNote=message(meta,"Загрузка доступна для файлов до 64 МиБ.");return}
        if(!(blob instanceof Blob)||blob.size!==row.size)throw Error();
        const link=add(meta,'a');
        link.download=row.name;
        link.href=URL.createObjectURL(blob);
        link.click();
        link.remove();
        setTimeout(()=>URL.revokeObjectURL(link.href),60000);
      }catch{
        if(!signal.aborted)downloadNote=message(meta,"Не удалось скачать файл. Обновите просмотр и проверьте доступ.");
      }finally{download.disabled=false}
    });
    let downloadNote;
    button(head,'↻','Обновить файл',()=>{stale.add(path);preview(row,reopen,line)});
    if(siblings.length>1){
      const i=siblings.indexOf(row);
      button(head,'‹','Предыдущий файл',()=>move(-1)).disabled=!i;
      button(head,'›','Следующий файл',()=>move(1)).disabled=i===siblings.length-1;
    }
    if(db(row.name))button(head,'Проверить обновления базы','',()=>{database=path;show('migrations')},'fx-link');
    history(main,path,reopen,row.changed&&row.size<=65536&&head);
    dialog.activity();
    const stage=add(main,'div','','fx-stage');
    const pending=message(stage,'Открываю файл…');
    const id=currentId();
    const data=await load('preview',path);
    if(!data)return;
    pending.remove();
    if(data instanceof Blob){
      stage.classList.add('fx-media');
      const video=data.type.startsWith('video/');
      const media=add(stage,video?'video':'img');
      if(video){media.controls=true;media.preload='metadata';media.playsInline=true}
      else{
        media.alt=row.name;
        media.onclick=()=>stage.classList.toggle('zoom');
        media.title='Изменить масштаб';
      }
      media.onerror=()=>{media.remove();message(stage,'Браузер не смог открыть этот формат.')};
      media.src=url(data);
      return;
    }
    if(data.text!==undefined){
      const {signal}=session;
      try{
        const render=await loadModule('fileText');
        if(!signal.aborted)await render({act,data,id,path,name:row.name,line,head,stage,dialog,attach,request,
          loadModule,button,add,message,signal,refresh:()=>{stale.add(path);preview(row,reopen,line)}});
      }catch{if(!signal.aborted)add(stage,'pre',data.text)}
    }else if(data.limit)message(stage,'Для просмотра нужен файл до '+size(data.limit)+'.');
    else message(stage,data.binary?'Двоичный файл · доступны только сведения о файле':'Предпросмотр недоступен. Файл защищён или перемещён.');
  }
  async function records(){
    const owner=session.signal;
    try{
      const render=await loadModule(view==='checks'?'fileChecks':'fileRecords');
      if(!owner.aborted)await render({view,related,body,button,add,message,filter,load,time,show,act,id:currentId(),dialog,attach,loadModule,fetchData,request,stale});
    }catch{if(!owner.aborted)message(body,'Журнал недоступен')}
  }
  async function migrations(){
    const {signal}=session;
    try{
      const render=await loadModule('fileMigrations');
      if(!signal.aborted)render({body,add,button,load,database,save:value=>database=value,pick:()=>{picking=true;show('files')}});
    }catch{if(!signal.aborted)message(body,'Проверка базы недоступна')}
  }
  function goBack(){
    if(selected)return browse(folder,selected.name);
    if(folder)return browse(up(folder),folder.split('/').pop());
    if(picking)return show('migrations');
    dialog.close();
  }
  function backInside(){
    const closeFind=dialog.querySelector('.fx-find-close');
    if(closeFind)return closeFind.click();
    if(related || view==='outside')show('files');
    else if(selected)goBack();
    else if(picking)show('migrations');
    else dialog.close();
  }
  dialog.oncancel=e=>{
    if(selected || picking || related || view==='outside'){e.preventDefault();backInside()}
  };
  function navigate(e){
    if(!dialog.open || (e.target!==document.body && !dialog.contains(e.target)))return;
    if(e.target===document.body && document.querySelectorAll('dialog[open]').length>1)return;
    if(e.isComposing)return;
    // Chromium can make subsequent dialog cancel events non-cancelable.
    // Handle Esc before native search inputs consume it to clear a query.
    if(e.key==='Escape' && !document.fullscreenElement){
      e.preventDefault();
      if(!e.repeat)backInside();
      return;
    }
    if(view!=='files')return;
    if(['VIDEO','SELECT'].includes(e.target.tagName))return;
    if(e.target.closest('.fx-find'))return;
    if(e.altKey && e.key==='ArrowLeft'){e.preventDefault();goBack();return}
    if(e.target.matches('.fx-name') && e.key.startsWith('Arrow')){
      e.preventDefault();
      const names=[...treePane.querySelectorAll('.fx-name')],i=names.indexOf(e.target);
      const line=e.target.parentNode,toggle=line.firstChild;
      if(e.key==='ArrowUp')names[i-1]?.focus();
      if(e.key==='ArrowDown')names[i+1]?.focus();
      if(e.key==='ArrowLeft'){
        if(toggle.ariaExpanded==='true'&&!toggle.disabled)toggle.click();
        else line.parentNode.previousElementSibling?.querySelector('.fx-name')?.focus();
      }
      if(e.key==='ArrowRight'){
        if(toggle.ariaExpanded==='false')toggle.click();
        else if(line.nextElementSibling?.matches('.fx-group'))names[i+1]?.focus();
      }
      return;
    }
    if(selected && ['ArrowLeft','ArrowRight'].includes(e.key))move(e.key==='ArrowLeft'?-1:1);
    if(!listing || e.target===search)return;
    if(e.key==='/'){e.preventDefault();search.focus()}
    if(listing.contains(e.target) && ['ArrowUp','ArrowDown'].includes(e.key)){
      e.preventDefault();
      (e.key==='ArrowUp'?e.target.previousElementSibling:e.target.nextElementSibling)?.focus();
    }
  }
  // A list update can detach the focused row before the next keystroke.
  window.addEventListener('keydown',navigate,true);
  dialog.onclose=()=>{window.removeEventListener('keydown',navigate,true);release();dialog.remove()};
  dialog.showModal();
  show(view);
};
