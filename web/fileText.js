// Load text-specific tools only for a readable file.
window.fileText=async({act,data,id,path,name,line,head,stage,dialog,attach,request,loadModule,button,add,message,signal,refresh})=>{
  if(act && data.revision){
    const edit=button(head,'Править','',async()=>{
      edit.disabled=true;
      try{
        const open=await loadModule('fileEditor');
        if(dialog.open && edit.isConnected)open({id,path,data,request,add,button,refresh});
      }catch{message(head,'Не удалось открыть редактор.')}
      finally{edit.disabled=false}
    },'fx-link');
  }
  if(!data.text)return message(stage,'Файл пуст');
  const find=button(head,'Найти','Найти в файле (Ctrl+F)',async()=>{
    const field=dialog.querySelector('.fx-find input');
    if(field){field.select();return}
    find.disabled=true;
    try{
      const [show,picker]=await Promise.all([loadModule('fileFind'),loadModule('attachment')]);
      if(dialog.open && !signal.aborted)show({find,stage,text:data.text,name,lines:picker.lines,add,button,attach,dialog});
    }catch{if(!signal.aborted)message(head,'Не удалось открыть поиск.')}
    finally{find.disabled=false}
  },'fx-link');
  document.addEventListener('keydown',e=>{
    if((e.ctrlKey||e.metaKey)&&!e.shiftKey&&!e.altKey&&e.code==='KeyF'&&
       dialog.open&&document.querySelectorAll('dialog[open]').length===1){
      e.preventDefault();
      find.click();
    }
  },{signal});
  if(attach && data.text.trim()){
    loadModule('fileExcerpt').then(init=>{
      if(!signal.aborted)init({head,stage,dialog,text:data.text,name,line,attach,button,loadModule,signal});
    }).catch(()=>{if(!signal.aborted)message(head,'Не удалось включить выбор строк.')});
  }
  function plain(){
    stage.replaceChildren();
    const pre=add(stage,'pre');
    if(!line){pre.textContent=data.text;return}
    // Avoid allocating an element or a substring for every line of a large file.
    const breaks=/\r\n?|\n/g;
    let start=0;
    for(let i=1;i<line;i++){
      if(!breaks.exec(data.text)){
        pre.textContent=data.text;
        message(stage,'Строки '+line+' нет. Всего строк '+i+'.');
        stage.prepend(stage.lastChild);
        return;
      }
      start=breaks.lastIndex;
    }
    const end=breaks.exec(data.text)?.index??data.text.length;
    pre.append(data.text.slice(0,start));
    const mark=add(pre,'mark',data.text.slice(start,end)||' ');
    pre.append(data.text.slice(end));
    requestAnimationFrame(()=>{if(mark.isConnected)mark.scrollIntoView({block:'center'})});
  }
  if(/\.(md|markdown)$/i.test(name) && new TextEncoder().encode(data.text).length<=256*1024){
    const toggle=button(head,'Исходник','',()=>render(!rich),'fx-link');
    let rich=false;
    async function render(enabled){
      rich=enabled;
      toggle.textContent=rich?'Исходник':'С разметкой';
      if(!rich)return plain();
      try{
        const markdown=await loadModule('markdown');
        if(!rich||!stage.isConnected)return;
        stage.replaceChildren();
        markdown(add(stage,'div'),request,data.text,loadModule);
      }catch{plain()}
    }
    render(!line);
  }else if(!line&&/\.(html?|svg)$/i.test(name)){
    try{(await loadModule('artifact')).file(head,stage,data.text,plain)}catch{plain()}
  }else plain();
};
