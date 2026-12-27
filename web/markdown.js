// Only the paired local renderer returns HTML. Never insert raw stream fragments as HTML.
let queue=Promise.resolve();
function sheet(name){
  const link=document.createElement('link');
  link.rel='stylesheet';
  link.href='./'+name+'.css';
  document.head.append(link);
}
sheet('markdown');
let highlight=false;

// Relative references in answers are local buttons. Never fetch to detect paths.
function sources(root,open){
  let left=256;
  const tree=document.createTreeWalker(root,4); // NodeFilter.SHOW_TEXT
  const nodes=[];
  for(let n;n=tree.nextNode();)if(!n.parentElement?.closest('pre,a,button'))nodes.push(n);
  for(const node of nodes){
    const text=node.data;
    const inline=node.parentElement?.tagName==='CODE';
    const pattern=inline?/^([^:\n]+?)(?::|#L)([1-9]\d{0,6})(?::\d+)?$/g:/(?:^|(?<=[\s(«]))([\p{L}\p{N}_.\-\/\\]+)(?::|#L)([1-9]\d{0,6})(?::\d+)?(?=$|[\s).,;»])/gu;
    let start=0;
    for(const m of text.matchAll(pattern)){
      const path=m[1].replaceAll('\\','/').replace(/^\.\//,'');
      if(path.length>512||!/[\w\p{L}.-]+\.[\p{L}\d]+$/u.test(path)||/[:?#<>]|(^|\/)\.{0,2}(\/|$)/.test(path))continue;
      const b=document.createElement('button');
      b.className='source';
      b.type='button';
      b.textContent=m[0];
      b.title='Открыть файл в проекте';
      b.onclick=()=>open({path,line:Number(m[2])});
      node.before(text.slice(start,m.index),b);
      start=m.index+m[0].length;
      if(!--left){node.data=text.slice(start);return}
    }
    if(start)node.data=text.slice(start);
  }
}

// Leave completed blocks alone, including selection, scroll and preview controls.
// Match attributes too (a partial link, task or syntax span may change meaning).
function reconcile(root,fresh){
  let old=root.firstChild;
  for(const next of [...fresh.childNodes]){
    if(old?.className==='artifact-open'){
      const block=old.nextSibling;
      if(block?.isEqualNode(next))old=block;
      else block?.remove();
    }
    if(!old){root.append(next);continue}
    const current=old;
    old=old.nextSibling;
    if(current.isEqualNode(next))continue;
    if(current.data && next.data?.startsWith(current.data))
      current.appendData(next.data.slice(current.length));
    else if(current.cloneNode().isEqualNode(next.cloneNode()))
      reconcile(current,next);
    else current.replaceWith(next);
  }
  while(old){
    const remove=old;
    old=old.nextSibling;
    remove.remove();
  }
}

window.markdown=(node,request,text,loadModule)=>{
  if(node.updateAnswer)return node.updateAnswer(text);
  let latest='',scheduled=false,tooLarge=false;
  async function render(){
    if(!node.isConnected)return;
    const source=latest;
    try{
      if(new Blob([source]).size>256*1024){
        tooLarge=true;
        throw Error();
      }
      const {html}=await request(source,undefined,'markdown');
      if(!node.isConnected)return;
      if(!html)throw Error();
      const template=document.createElement('template');
      template.innerHTML=html;
      const body=template.content;
      for(const a of body.querySelectorAll('a[href]')){
        a.target='_blank';
        a.rel='noopener noreferrer';
      }
      if(node.openSource)sources(body,node.openSource);
      if(!highlight&&body.querySelector('pre span')){
        sheet('highlight');
        highlight=true;
      }
      // A late response may already have a plain continuation. Never paint a
      // second, unformatted copy below lists, tables or code while waiting.
      const p=body.lastElementChild;
      const extra=latest.slice(source.length);
      if(p?.tagName==='P' && !source.endsWith('\n')){
        // The renderer inserts a final LF after </p> and trims spaces. A
        // partial SSE replay can end here without another chunk in flight.
        p.nextSibling?.remove();
        p.append(source.match(/[ \t]*$/)[0]+(/^[\p{L}\d \t]+$/u.test(extra)?extra:''));
      }
      reconcile(node,body);
      node.className='md';
      if(node.querySelector('pre'))loadModule('artifact').then(attach=>attach(node,source)).catch(()=>{});
    }catch{
      node.className='';
      node.textContent=latest;
    }
    scheduled=false;
    if(latest!==source)schedule();
  }
  function schedule(){
    if(scheduled||tooLarge)return;
    scheduled=true;
    setTimeout(()=>{queue=queue.then(render,render)},latest.length>16384?200:45);
  }
  node.updateAnswer=value=>{
    if(value.length<=latest.length)return;
    if(tooLarge)node.firstChild.appendData(value.slice(latest.length));
    latest=value;
    schedule();
  };
  node.updateAnswer(text);
};
