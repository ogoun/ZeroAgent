// Only render an allowlisted copy of code or a masked file preview.
const htmlTags=new Set('article aside header footer main div span section p pre code blockquote small strong em b i s sub sup br h1 h2 h3 h4 h5 h6 hr ul ol li dl dt dd details summary table thead tbody tfoot tr td th caption figure figcaption time mark kbd samp'.split(' '));
const shapes=new Set('svg g line circle rect ellipse polyline polygon path text tspan title desc'.split(' '));
const ns='http://www.w3.org/2000/svg';
function el(tag,attrs={},text){
  const node=document.createElement(tag);
  for(const [k,v] of Object.entries(attrs))node.setAttribute(k,v);
  if(text)node.textContent=text;
  return node;
}
function svg(tag,attrs,text){
  const node=document.createElementNS(ns,tag);
  for(const [k,v] of Object.entries(attrs))node.setAttribute(k,v);
  if(text)node.textContent=text;
  return node;
}

// Only plain geometric values and literal colors. No URLs, external resources,
// CSS, forms, nested browsing contexts, handlers, id/name or custom elements.
function clean(source){
  const parsed=el('template'), result=el('main');
  parsed.innerHTML=source;
  let left=3000;
  function copy(parent,raw,depth){
    if(depth>40||--left<0)throw Error();
    if(raw.nodeType===3){parent.append(raw.data);return}
    if(raw.nodeType!==1)return;
    const tag=raw.localName;
    let node;
    if(raw.namespaceURI===ns&&shapes.has(tag)){
      const attrs={};
      for(const {name,value} of raw.attributes){
        if(/^(fill|stroke)$/.test(name)&&/^(#[0-9a-f]{3,8}|[a-z]{1,24})$/i.test(value))attrs[name]=value;
        if(/^(x|y|x1|x2|y1|y2|cx|cy|rx|ry|r|width|height|stroke-width|font-size|opacity|viewBox|points)$/.test(name)&&/^[-+0-9eE,%. ]+$/.test(value))attrs[name]=value;
        if(name==='d'&&/^[-+0-9eE,. MmLlHhVvCcSsQqTtAaZz]+$/.test(value))attrs.d=value;
        if(name==='text-anchor'&&/^(middle|start|end)$/.test(value))attrs[name]=value;
      }
      if(tag==='svg'&&attrs.viewBox){attrs.width='100%';delete attrs.height}
      node=svg(tag,attrs);
    }else if(raw.namespaceURI==='http://www.w3.org/1999/xhtml'&&typeof tag==='string'&&htmlTags.has(tag)){
      node=el(tag);
      if(tag==='details'&&raw.hasAttribute('open'))node.open=true;
    }else return;
    parent.append(node);
    for(const child of raw.childNodes)copy(node,child,depth+1);
  }
  for(const child of parsed.content.childNodes)copy(result,child,0);
  return result;
}

// A small linear Mermaid subset. Leave unsupported diagrams as source.
function chain(raw){
  const match=raw.trim().match(/^(?:graph|flowchart)\s+(LR|TD|TB)[;\s]+([\s\S]+?)\s*;?$/);
  if(!match)return;
  const seen=new Set();
  const labels=match[2].split(/\s*-->\s*/).map(s=>{
    const item=s.match(/^([A-Za-z_]\w{0,31})(?:\[([^\[\]\n<>]{1,32})\])?$/);
    if(!item||seen.has(item[1]))return;
    seen.add(item[1]);
    return item[2]||item[1];
  });
  if(labels.length>=2&&labels.length<=16&&labels.every(Boolean))return {labels,across:match[1]==='LR'};
}
function diagram({labels,across}){
  if(across&&labels.length*165>Math.min(innerWidth*.9,870))across=false;
  const box=svg('svg',{viewBox:'0 0 '+(across?labels.length*204:204)+' '+(across?88:labels.length*88),width:'100%'});
  labels.forEach((text,i)=>{
    const x=across?i*204:0,y=across?0:i*88;
    if(i)box.append(svg('path',{fill:'#37786a',d:across?'M'+(x-22)+' 34 h18 v-5 l10 7 -10 7 v-5 h-18z':'M89 '+(y-20)+' v16 h-5 l7 10 7 -10 h-5 v-16z'}));
    box.append(svg('rect',{x:x+8,y:y+8,width:166,height:54,rx:11,fill:'#e2f5ee',stroke:'#9bcdbc'}),
      svg('text',{x:x+91,y:y+40,'font-family':'sans-serif','font-size':Math.min(16,246/text.length),'text-anchor':'middle',fill:'#104f47'},text));
  });
  return box;
}

const entries=new WeakMap();
let styled=false;
function styles(){
  if(!styled){document.head.append(el('link',{rel:'stylesheet',href:'./artifact.css'}));styled=true}
}
function documentFor(item){
  const node=item.flow?diagram(item.flow):clean(item.source);
  if(!node.children.length&&!node.textContent.trim())throw Error();
  return '<!doctype html><meta charset="utf-8"><meta http-equiv="Content-Security-Policy" content="default-src \'none\'; base-uri \'none\'; form-action \'none\'"><title>ZeroAgent</title>'+node.outerHTML;
}
const preview=()=>el('iframe',{sandbox:'',title:'Изолированный просмотр',referrerpolicy:'no-referrer'});
const policy='Скрипты, внешние ресурсы и стили отключены.';
window.artifact=(root,answer='')=>{
  if(!root.isConnected)return;
  for(const block of root.querySelectorAll('pre')){
    if(entries.has(block))continue;
    const source=block.textContent.trim();
    if(source.length>65536)continue;
    const flow=block.matches('.mermaid-src')&&chain(source);
    const kind=flow?'диаграммы':/^(?:<!doctype html>\s*)?<html(?:\s[^>]*)?>[\s\S]*<\/html>$/i.test(source)?'HTML':
      /^<svg(?:\s[^>]*)?>[\s\S]*<\/svg>$/i.test(source)?'SVG':'';
    if(!kind)continue;
    styles();
    entries.set(block,{kind,flow,source});
    const button=el('button',{type:'button',class:'artifact-open'},'Просмотр '+kind);
    button.onclick=()=>open(block,root);
    block.before(button);
  }
  const block=root.querySelector('pre');
  const current=entries.get(block);
  const panel=block?.previousSibling;
  if(current?.kind!=='HTML'||panel?.tagName!=='BUTTON'||!root.closest('article.delta')||
     root.querySelectorAll('pre').length!==1||!/^(\x60{3}|~{3})html[ \t]*\r?\n[\s\S]*\n\1$/i.test(answer.trim()))return;
  let doc;
  try{doc=documentFor(current)}catch{return}
  const box=el('div',{class:'artifact-open'});
  const toggle=el('button',{type:'button'},'Исходник');
  const save=el('button',{type:'button'},'Сохранить вид SVG');
  const frame=preview();
  frame.srcdoc=doc;
  toggle.onclick=()=>{
    frame.hidden=!frame.hidden;
    toggle.textContent=frame.hidden?'Просмотр':'Исходник';
    save.hidden=frame.hidden;
  };
  save.onclick=()=>{
    const w=frame.clientWidth,h=frame.clientHeight;
    const image=svg('svg',{width:w,height:h});
    const area=svg('foreignObject',{x:8,y:8,width:w-16,height:h-16});
    area.append(clean(current.source));
    image.append(svg('rect',{width:w,height:h,fill:'white'}),area);
    const url=URL.createObjectURL(new Blob([new XMLSerializer().serializeToString(image)],{type:'image/svg+xml'}));
    el('a',{href:url,download:'zeroagent.svg'}).click();
    setTimeout(()=>URL.revokeObjectURL(url),30000);
  };
  panel.before(box);
  box.append(panel,toggle,save,frame,el('small',{},policy));
};

// A file has no message feed. Never combine versions from files with chat answers.
window.artifact.file=(head,stage,source,plain)=>{
  if(!stage.isConnected || source.length>65536)return plain();
  const doc=documentFor({source});
  styles();
  const toggle=el('button',{type:'button',class:'fx-link'});
  head.append(toggle);
  function render(rich){
    toggle.textContent=rich?'Исходник':'Просмотр';
    toggle.onclick=()=>render(!rich);
    if(!rich)return plain();
    const frame=preview();
    frame.srcdoc=doc;
    stage.replaceChildren(el('p',{class:'file-policy'},policy),frame);
  }
  render(true);
};

function open(block,root){
  const current=entries.get(block);
  const owner=block.closest('dialog');
  const scope=block.closest('.feed')||root;
  const versions=Array.from(scope.querySelectorAll('pre'),b=>entries.get(b)).filter(e=>e?.kind===current.kind);
  const modal=el('dialog',{class:'artifact-dialog','aria-label':'Просмотр результата'});
  const header=el('div',{class:'artifact-bar'}), select=el('select',{'aria-label':'Версия'});
  versions.forEach((_,i)=>select.add(new Option('Версия '+(i+1)+' из '+versions.length,i)));
  select.value=String(versions.indexOf(current));
  select.hidden=versions.length<2;
  const close=el('button',{type:'button'},'Закрыть');
  header.append(el('strong',{},'Просмотр результата'),select,close);
  const frame=preview();
  const note=el('p',{},(versions.length>1?'Фрагменты одного типа по порядку. ':'')+policy);
  const save=el('a',{},'Сохранить HTML');
  const error=el('p',{role:'alert'},'Не удалось построить предпросмотр. Исходный код доступен после закрытия окна.');
  modal.append(header,note,frame,error,save);
  let link;
  function update(){
    if(link)URL.revokeObjectURL(link);
    const item=versions[select.selectedIndex];
    frame.hidden=save.hidden=true;
    frame.removeAttribute('srcdoc');
    save.removeAttribute('href');
    error.hidden=false;
    try{
      const doc=documentFor(item);
      frame.srcdoc=doc;
      link=URL.createObjectURL(new Blob([doc],{type:'text/html;charset=utf-8'}));
      save.href=link;
      save.download='zeroagent-'+(select.selectedIndex+1)+'.html';
      frame.hidden=save.hidden=false;
      error.hidden=true;
    }catch{}
  }
  select.onchange=update;
  close.onclick=()=>modal.close();
  owner?.addEventListener('close',close.onclick);
  modal.onclose=()=>{
    owner?.removeEventListener('close',close.onclick);
    if(link)URL.revokeObjectURL(link);
    modal.remove();
  };
  document.body.append(modal);
  update();
  modal.showModal();
}
