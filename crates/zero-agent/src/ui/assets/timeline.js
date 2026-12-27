// Loaded on demand. One read-only snapshot, newest rows first, fixed height.
// The scroll handler never reads layout or fetches subsequent pages.
const height=68, margin=12;

function node(parent,tag,text){
  const el=document.createElement(tag);
  if(text!==undefined)el.textContent=text;
  parent.append(el);
  return el;
}

function list(dialog,items){
  const viewport=node(dialog,'section');
  viewport.tabIndex=0;
  viewport.setAttribute('role','list');
  viewport.setAttribute('aria-label',"Newest events first");
  const space=node(viewport,'div');
  space.style.height=height*items.length+'px';
  const rows=[];
  let first=-1;

  function paint(force=false){
    const top=Math.max(0,Math.floor(viewport.scrollTop/height));
    const start=Math.max(0,Math.min(top-margin,items.length-rows.length));
    if(!force && (start===first || (start>0 && Math.abs(start-first)<margin/2)))return;
    first=start;
    for(let i=0;i<rows.length;i++){
      const index=start+i;
      const row=rows[index%rows.length];
      if(!force&&row.index===index)continue;
      const [seq,ts,kind,agent]=items[items.length-index-1];
      row.index=index;
      row.element.setAttribute('aria-posinset',index+1);
      row.element.style.transform='translateY('+index*height+'px)';
      row.label.textContent='#'+seq+' · '+kind;
      row.time.textContent=ts;
      row.run.textContent=agent;
    }
  }
  function fit(h,reset=false){
    const size=Math.min(items.length,Math.ceil(h/height)+2*margin+1);
    if(!reset&&size===rows.length)return;
    while(rows.length>size)rows.pop().element.remove();
    while(rows.length<size){
      const element=node(space,'div');
      element.setAttribute('role','listitem');
      element.style.height=height+'px';
      rows.push({element,label:node(element,'b'),time:node(element,'time'),run:node(element,'code')});
    }
    for(const row of rows)row.element.setAttribute('aria-setsize',items.length);
    paint(true);
  }
  const resize=new ResizeObserver(([entry])=>fit(entry.contentRect.height));
  resize.observe(viewport);
  viewport.addEventListener('scroll',()=>paint(),{passive:true});
  dialog.addEventListener('close',()=>resize.disconnect(),{once:true});
  viewport.focus();
  return data=>{
    items=data;
    viewport.scrollTop=0;
    space.style.height=height*items.length+'px';
    fit(viewport.clientHeight,true);
  };
}

let styles;
function stylesheet(){
  return styles??=new Promise((resolve,reject)=>{
    const link=document.createElement('link');
    link.rel='stylesheet';
    link.href='./timeline.css';
    link.onload=resolve;
    link.onerror=()=>{styles=null;link.remove();reject();};
    document.head.append(link);
  });
}

window.timeline=async (id,read)=>{
  if(document.querySelector('dialog.timeline'))return;
  const dialog=node(document.body,'dialog');
  dialog.className='timeline';
  dialog.setAttribute('aria-label',"Event feed");
  const head=node(dialog,'header');
  const title=node(head,'strong',"Event feed");
  node(head,'button',"Close").onclick=()=>dialog.close();
  const status=node(dialog,'p',"Reading log…");
  status.setAttribute('role','status');
  const signal=new AbortController();
  dialog.addEventListener('close',()=>{
    signal.abort();
    dialog.remove();
  },{once:true});
  dialog.showModal();
  try{
    const [[more,items]]=await Promise.all([read(id,signal.signal,'timeline'),stylesheet()]);
    if(!dialog.open)return;
    if(!items.length){status.textContent="No events in the log.";return;}
    title.textContent="Events "+(more?"recently ":'')+items.length;
    status.textContent=more?"Recent project events. Use /journal for earlier entries. "+items[0][0]:
      "Project log snapshot, newest events first.";
    const note=status.textContent,bar=node(dialog,'div');
    const q=node(bar,'input'),kind=node(bar,'select');
    q.type='search';q.autocomplete='off';q.placeholder="Number, time, type, ID";
    q.setAttribute('aria-label',"Search events");
    kind.setAttribute('aria-label',"Event type");
    kind.add(new Option("All types",''));
    for(const k of [...new Set(items.map(r=>r[2]))].sort())kind.add(new Option(k,k));
    const show=list(dialog,items);
    let timer;
    function filter(){
      clearTimeout(timer);
      const s=q.value.trim().toLowerCase(),k=kind.value;
      const data=s||k?items.filter(([n,t,e,a])=>
        (!k||e===k)&&(s.startsWith('#')?'#'+n===s:
          !s||String(n).includes(s)||e.includes(s)||t.toLowerCase().includes(s)||a.toLowerCase().includes(s))):items;
      status.textContent=data===items?note:data.length?"Found "+data.length+" of "+items.length:"No matches";
      show(data);
    }
    kind.onchange=filter;
    q.oninput=()=>{clearTimeout(timer);timer=setTimeout(filter,120)};
    dialog.onkeydown=e=>{
      if(e.isComposing)return;
      if((e.ctrlKey||e.metaKey)&&e.code==='KeyF'){
        e.preventDefault();q.focus();q.select();
      }else if(e.key==='Escape'&&(q.value||kind.value)){
        e.preventDefault();q.value=kind.value='';filter();q.focus();
      }
    };
    dialog.addEventListener('close',()=>clearTimeout(timer),{once:true});
  }catch{
    status.textContent="Could not open the log. Close the window and try again in the current project.";
  }
};
