// Result ids arrive in a server event, never through model-authored Markdown.
import {table} from './resultTable.js';

function el(root,tag,text='',cls=''){
  const node=document.createElement(tag);
  node.className=cls;node.textContent=text;root.append(node);return node;
}
function button(root,text,action){
  const node=el(root,'button',text);node.type='button';node.onclick=action;return node;
}
function styles(){
  if(!document.getElementById('results-style'))
    document.head.append(Object.assign(document.createElement('link'),{id:'results-style',rel:'stylesheet',href:'./results.css'}));
}
function modal(title,owner){
  const controller=new AbortController();
  const dialog=el(document.body,'dialog','','za-result za-modal');
  dialog.setAttribute('aria-label',title);
  const bar=el(dialog,'header','','za-bar');
  el(bar,'strong',title);
  const close=button(bar,'×',()=>dialog.close());
  close.setAttribute('aria-label','Закрыть окно (Esc)');
  const pane=el(dialog,'div','','za-inner');
  const stop=()=>dialog.close();
  owner.addEventListener('abort',stop,{once:true});
  dialog.onclose=()=>{
    owner.removeEventListener('abort',stop);
    controller.abort();dialog.remove();
  };
  dialog.showModal();
  return {pane,signal:controller.signal};
}
async function query(cx,action,reference){
  const {request,current,signal}=cx;
  for(let n=0;n<5;n++){
    signal.throwIfAborted();
    const id=current();
    if(id)try{
      const data=await request({id,action,reference},signal,'workspace');
      signal.throwIfAborted();
      if(data.untrusted)throw Error();
      return data;
    }catch(error){if(current()===id&&n>=1)throw error}
    await new Promise(resolve=>setTimeout(resolve,200*(n+1)));
  }
  throw Error();
}
function explanation(cx){
  if(!cx.item)return '';
  const feed=cx.feed();
  if(cx.item.run)return feed.filter(x=>x.run===cx.item.run&&x.kind==='delta').map(x=>x.text).join('\n\n');
  // Reopened turns have no live run. Only use the reply attached to this turn.
  let index=feed.indexOf(cx.item);
  if(index<0)return '';
  while(feed[++index]?.kind==='artifact'){}
  const reply=feed[index];
  return reply?.kind==='delta'&&!reply.run?reply.text:'';
}
function caption(row){
  return row.title+' · v'+row.version;
}
async function report(cx,rows){
  const {pane,signal}=modal('Отчёт в ZeroAIMemory',cx.signal);
  const id=cx.current();
  try{
    const state=await cx.request({id,action:'project'},signal,'memory');
    if(state.mode!=='full'||!state.binding)throw Error();
    const render=await cx.load('reportReview');
    if(signal.aborted)return;
    const list=el(pane,'ol');
    for(const row of rows)el(list,'li',caption(row)+' · '+row.path);
    render({id,request:cx.request,state,root:el(pane,'div','','za-report'),el,button,
      answer:{artifacts:rows.map(r=>r.id),text:explanation(cx),title:rows.length===1?rows[0].title:''},activity:{busy:false}});
  }catch{el(pane,'p','Дождитесь окончания задачи и проверьте, что у агента есть полный доступ к памяти проекта.')}
}
function copy(cx,row){
  const {pane,signal}=modal('Сохранить копию в проект',cx.signal);
  const input=el(el(pane,'label','Новый файл в существующей папке проекта'),'input');
  input.value=row.path.split('/').pop().replace(/(\.[^.]+)?$/,(_,ext)=>'-v'+row.version+(ext||''));
  const note=el(pane,'p','Существующие файлы сохранятся. Расширение менять нельзя.');
  note.role='status';
  const save=button(pane,'Сохранить копию',async()=>{
    save.disabled=input.disabled=true;
    try{
      const data=await cx.request({id:cx.current(),path:input.value,artifact:row.id,
        text:'',revision:'',confirm:true},signal,'file-edit');
      if(!data.saved)throw Error();
      note.textContent='Копия сохранена'+' · '+input.value;
      save.remove();
    }catch{
      save.disabled=input.disabled=false;
      note.textContent='Дождитесь окончания задачи, проверьте доступ и укажите свободное имя в существующей папке.';
    }
  });
  input.focus();input.select();
}
function urlFor(blob,type,signal){
  signal.throwIfAborted();
  const url=URL.createObjectURL(type?blob.slice(0,blob.size,type):blob);
  signal.addEventListener('abort',()=>URL.revokeObjectURL(url),{once:true});
  return url;
}
function details(root,row){
  const meta=el(root,'details');
  el(meta,'summary',row.path+' · '+(row.size<1024?row.size+' B':(row.size/1024).toLocaleString(undefined,{maximumFractionDigits:1})+' KiB')+' · '+new Date(row.created).toLocaleString());
  el(meta,'code',row.id);
  el(meta,'div','BLAKE3 · '+row.digest);
  el(meta,'div','Запуск · '+row.run);
}
const images={png:'png',jpg:'jpeg',jpeg:'jpeg',gif:'gif',webp:'webp',avif:'avif',svg:'svg+xml',bmp:'bmp',apng:'apng'};
const media={mp3:'audio/mpeg',wav:'audio/wav',m4a:'audio/mp4',aac:'audio/aac',oga:'audio/ogg',ogg:'audio/ogg',opus:'audio/ogg',flac:'audio/flac',weba:'audio/webm',mp4:'video/mp4',m4v:'video/mp4',webm:'video/webm',ogv:'video/ogg',mov:'video/quicktime'};
function controls(parent,plus,minus,reset){
  button(parent,'−',minus).ariaLabel='Уменьшить';
  button(parent,'+',plus).ariaLabel='Увеличить';
  button(parent,'↺',reset).ariaLabel='Сбросить масштаб';
}
async function pdfView(root,bar,blob,signal){
  const pdf=await import(/* @vite-ignore */ new URL('pdf.js',document.baseURI).href);
  pdf.GlobalWorkerOptions.workerSrc=new URL('pdf.worker.js',document.baseURI).href;
  const data=new Uint8Array(await blob.arrayBuffer());
  signal.throwIfAborted();
  const task=pdf.getDocument({data,isEvalSupported:false,useWasm:false,disableFontFace:true,
    isOffscreenCanvasSupported:false,maxImageSize:16000000});
  signal.addEventListener('abort',()=>task.destroy().catch(()=>{}),{once:true});
  const doc=await task.promise;
  let index=1;
  const back=button(bar,'‹',()=>draw(index-1)),count=el(bar,'span'),next=button(bar,'›',()=>draw(index+1));
  back.ariaLabel='Предыдущая страница';next.ariaLabel='Следующая страница';
  async function draw(n){
    back.disabled=next.disabled=true;
    const page=await doc.getPage(n);
    const size=page.getViewport({scale:1});
    const viewport=page.getViewport({scale:Math.min(1400/size.width,2200/size.height,4)});
    const canvas=document.createElement('canvas');
    canvas.width=viewport.width;canvas.height=viewport.height;
    await page.render({canvas,viewport}).promise;
    if(signal.aborted)return;
    page.cleanup();
    root.replaceChildren(canvas);
    index=n;count.textContent=n+' / '+doc.numPages;
    back.disabled=index<=1;next.disabled=index>=doc.numPages;
  }
  await draw(1);
}
async function preview(root,bar,row,blob,cx){
  const ext=row.path.split('.').pop().toLowerCase();
  const {load,request,signal}=cx;
  const fallback=()=>el(root,'p','Предпросмотр недоступен. Скачайте файл для просмотра.');
  if(Object.hasOwn(images,ext)){
    const img=el(root,'img');
    img.alt=row.title;
    img.onerror=()=>{img.remove();fallback()};
    img.src=urlFor(blob,'image/'+images[ext],signal);
    function zoom(n){
      root.dataset.zoom=String(Math.max(0,Math.min(3,n)));
      img.classList.toggle('magnified',!!+root.dataset.zoom);
    }
    const step=n=>zoom(Number(root.dataset.zoom||0)+n);
    img.onclick=()=>step(+root.dataset.zoom===3?-3:1);
    controls(bar,()=>step(1),()=>step(-1),()=>zoom(0));
  }else if(Object.hasOwn(media,ext)){
    const type=media[ext], player=el(root,type.split('/')[0]);
    player.controls=true;player.playsInline=true;player.preload='metadata';
    player.onerror=fallback;
    player.src=urlFor(blob,type,signal);
    signal.addEventListener('abort',()=>{player.onerror=null;player.pause();player.removeAttribute('src');player.load()},{once:true});
  }else if(ext==='pdf')await pdfView(root,bar,blob,signal);
  else if(['xlsx','csv','tsv','json','jsonl'].includes(ext)&&blob.size<=16*1024*1024)
    await table({root,bar,blob,ext,el,button,controls,signal});
  else if(/^(md|markdown|html?|txt|log|xml|ya?ml|rs|js|ts|py|sql|css|toml)$/.test(ext)){
    const text=await blob.slice(0,256*1024).text();
    const plain=()=>{root.replaceChildren();el(root,'pre',text)};
    if(/^html?/.test(ext))(await load('artifact')).file(bar,root,text,plain);
    else if(ext==='md'||ext==='markdown')(await load('markdown'))(el(root,'div'),request,text,load);
    else plain();
    if(blob.size>256*1024)el(root,'small','Показано начало файла');
  }else fallback();
}
async function display(root,row,cx,large=false){
  root.replaceChildren();
  root.classList.add('za-result');
  const title=el(root,'div','','za-bar');
  if(!large){
    el(title,'strong',caption(row));
    button(title,'Развернуть',()=>{
      root.querySelector('video,audio')?.pause();
      const {pane,signal}=modal(caption(row),cx.signal);
      display(pane,row,{...cx,signal},true);
    });
  }
  details(root,row);
  const bar=el(root,'div','','za-bar'),stage=el(root,'div','','za-stage');
  const wait=el(stage,'p','Загрузка…');
  try{
    const file=await query(cx,'artifact',row.id);
    if(!(file instanceof Blob)||file.size!==row.size)throw Error();
    wait.remove();
    const download=el(bar,'a','Скачать');
    download.href=urlFor(file,'',cx.signal);download.download=row.path.split(/[\\/]/).pop();
    button(bar,'В проект',()=>copy(cx,row));
    button(bar,'В отчёт',()=>report(cx,[row]));
    await preview(stage,bar,row,file,cx);
  }catch{
    if(cx.signal.aborted)return;
    wait.remove();
    el(stage,'p','Не удалось открыть результат');
    button(stage,'Повторить',()=>display(root,row,cx,large));
  }
}
async function card(root,data,cx){
  styles();
  if(data.report){
    const {id,url}=data.report;
    el(root,'strong','Отчёт в ZeroAIMemory'+' · '+id);
    if(/^https?:\/\//i.test(url))
      Object.assign(el(root,'a','Открыть отчёт в ZeroAIMemory'),{href:url,target:'_blank',rel:'noopener noreferrer'});
    return;
  }
  if(!/^[a-f0-9]{32}$/.test(data.id))return;
  root.replaceChildren();
  try{
    const row=await query(cx,'artifact_meta',data.id);
    if(cx.signal.aborted)return;
    const lazy=new IntersectionObserver(entries=>{
      if(!entries.some(e=>e.isIntersecting))return;
      lazy.disconnect();display(root,row,cx);
    },{rootMargin:'320px'});
    el(root,'strong',caption(row));lazy.observe(root);
    cx.signal.addEventListener('abort',()=>lazy.disconnect(),{once:true});
  }catch{
    if(!cx.signal.aborted)button(root,'Открыть результат',()=>card(root,data,cx));
  }
}
async function library(root,cx){
  styles();
  const box=el(root,'section','','za-result za-catalog');
  const bar=el(box,'div','','za-bar');
  const selected=new Map();
  const save=button(bar,'В отчёт',()=>report(cx,[...selected.values()]));
  save.disabled=true;
  const count=el(bar,'span');
  const rows=el(box,'div');
  let offset=0;
  const next=button(box,'Показать ещё',page);
  async function page(){
    next.disabled=true;
    try{
      const data=await query(cx,'artifacts',String(offset));
      for(const row of data.items){
        const line=el(rows,'div','','za-row');
        const pick=el(line,'input');pick.type='checkbox';pick.ariaLabel=caption(row);
        pick.onchange=()=>{
          if(pick.checked)selected.set(row.id,row);else selected.delete(row.id);
          const over=selected.size>64||[...selected.values()].reduce((sum,r)=>sum+r.size,0)>200*1024*1024;
          count.textContent=String(selected.size)+(over?' · '+'Для отчёта выберите до 64 файлов общим размером до 200 МиБ.':'');
          save.disabled=!selected.size||over;
        };
        const open=button(line,caption(row),()=>{
          const {pane,signal}=modal(caption(row),cx.signal);
          display(pane,row,{...cx,signal},true);
        });
        el(open,'small',row.path+' · '+new Date(row.created).toLocaleString());
      }
      offset+=data.items.length;
      next.hidden=!data.more;
      if(!offset)el(box,'p','Здесь появятся результаты из диалогов проекта. Попросите агента показать файл в чате.');
    }catch{next.textContent='Не удалось открыть результаты. Повторить'}
    next.disabled=false;
  }
  await page();
}
window.results={card,library};
