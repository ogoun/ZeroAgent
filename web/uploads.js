// File picker, clipboard and drag/drop use the same validation, with no draft
// mutation until the entire selection is ready. Never fetch dragged URLs.
const sizeLimit=8*1024*1024, pixelLimit=16777216;
const invalid='Нужны PNG, JPEG или WebP до 8192 пикселей по стороне. Общий предел для изображений — 8 МиБ и 16 Мп.';
const limit='К сообщению можно приложить до четырёх файлов. Текст суммарно до 8 КиБ.';
async function picture(file){
  if(!file.size)return;
  if(file.size>sizeLimit)throw new Error(invalid);
  const bytes=new Uint8Array(await file.slice(0,12).arrayBuffer());
  const tag=new TextDecoder().decode(bytes);
  const type=bytes[0]===137&&tag.slice(1,4)==='PNG'?'png':
    bytes[0]===255&&bytes[1]===216&&bytes[2]===255?'jpeg':
    tag.startsWith('RIFF')&&tag.slice(8)==='WEBP'?'webp':'';
  if(!type){
    if(file.type.startsWith('image/')||/\.(png|jpe?g|webp|gif|svg|bmp|heic|avif)$/i.test(file.name))throw new Error(invalid);
    return;
  }
  const blob=file.slice(0,file.size,'image/'+type),url=URL.createObjectURL(blob);
  try{
    const img=new Image();
    img.src=url;
    await img.decode();
    const pixels=img.naturalWidth*img.naturalHeight;
    if(!pixels||pixels>pixelLimit||Math.max(img.naturalWidth,img.naturalHeight)>8192)throw new Error(invalid);
    const image=await new Promise((ok,fail)=>{
      const reader=new FileReader();
      reader.onload=()=>ok(reader.result);
      reader.onerror=fail;
      reader.readAsDataURL(blob);
    });
    return {name:file.name,image,blob,pixels};
  }catch{throw new Error(invalid)}
  finally{URL.revokeObjectURL(url)}
}

window.uploads=async(selected,current,loadModule)=>{
  const files=[...current];
  if(files.length+selected.length>4)throw new Error(limit);
  const prepare=await loadModule('attachment');
  for(const file of selected){
    const value=await picture(file) || await prepare(file,loadModule);
    if(!value)return;
    files.push(value);
  }
  if(files.reduce((n,f)=>n+new TextEncoder().encode(f.text||'').length,0)>8192)throw new Error(limit);
  if(files.reduce((n,f)=>n+(f.blob?.size||0),0)>sizeLimit||files.reduce((n,f)=>n+(f.pixels||0),0)>pixelLimit)throw new Error(invalid);
  return files;
};

window.uploads.listen=(form,load,id,current,reading,set,error,general)=>{
  const picker=document.createElement('input');
  picker.type='file';
  picker.multiple=true;
  if(!document.querySelector('link[href="/composer.css"]')){
    const css=document.createElement('link');
    css.rel='stylesheet';
    css.href='./composer.css';
    document.head.append(css);
  }
  const controller=new AbortController();
  const on=(node,event,handler)=>node.addEventListener(event,handler,{signal:controller.signal});
  on(form,'mouseover',e=>{const b=e.target.closest('.upload');if(b)b.title='Прикрепить или перетащить PNG, JPEG, WebP, текст или CSV'});
  async function add(files){
    const before=id();
    if(!before||!files.length)return;
    const items=[...files];
    picker.value='';
    reading(true);
    error('');
    try{
      const next=await window.uploads(items,current()||[],load);
      reading(false);
      if(next && form.isConnected && id()===before)set(next);
    }catch(e){reading(false);error(e.message)}
  }
  on(form,'click',e=>{if(e.target.closest('.upload'))picker.click()});
  on(picker,'change',()=>add(picker.files));
  on(form,'paste',e=>{
    if(id() && e.clipboardData?.files.length){
      e.preventDefault();
      add(e.clipboardData.files);
    }
  });
  const drag=e=>{
    if(!e.dataTransfer.types.includes('Files'))return;
    e.preventDefault();
    const here=id() && form.contains(e.target);
    form.classList.toggle('dropping',!!here && e.type==='dragover');
    e.dataTransfer.dropEffect=here?'copy':'none';
    if(e.type==='drop' && here)add(e.dataTransfer.files);
  };
  on(window,'dragover',drag);
  on(window,'drop',drag);
  on(window,'dragleave',e=>{if(!form.contains(e.relatedTarget))form.classList.remove('dropping')});
  const node=form.querySelector('.attachments');
  let dispose;
  function draw(){
    dispose?.();
    node.replaceChildren();
    const files=current();
    dispose=files && window.uploads.preview(node,files,general(),i=>{
      if(id()){
        set(files.length>1?files.filter((_,k)=>k!==i):null);
        error('');
        form.querySelector('textarea').focus();
      }
    });
  }
  draw();
  return {draw,close(){controller.abort();dispose?.()}};
};

window.uploads.preview=(node,files,general,remove)=>{
  const urls=[];
  const add=(parent,tag,text)=>{
    const el=document.createElement(tag);
    if(text)el.textContent=text;
    parent.append(el);
    return el;
  };
  files.forEach((f,i)=>{
    const row=add(node,'div');
    row.className='attachment';
    const button=add(row,'button','Убрать файл');
    button.type='button';
    button.onclick=()=>remove(i);
    if(f.blob){
      const image=add(row,'img');
      image.alt='';
      image.src=URL.createObjectURL(f.blob);
      urls.push(image.src);
      row.append(f.name);
    }else{
      const details=add(row,'details');
      add(details,'summary',f.name+' · '+new TextEncoder().encode(f.text).length+' Б');
      add(details,'pre',f.text);
    }
  });
  if(files.some(f=>f.blob))add(node,'small','Изображения получит локальная модель. В журнале останутся только их имена и ответ.');
  if(!general && files.some(f=>f.text))add(node,'small','При отправке текст получит модель. Копия останется в журнале проекта.');
  return ()=>urls.forEach(url=>URL.revokeObjectURL(url));
};
