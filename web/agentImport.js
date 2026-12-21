// Read only the file selected by the user. For settings, discard everything
// except literal, known preference values before the network boundary.
function settings(source){
  const cfg=JSON.parse(source);
  if(!cfg||typeof cfg!=='object'||Array.isArray(cfg))return '';
  const out=[];
  function pick(key,values=[true,false]){
    if(Object.hasOwn(cfg,key)&&values.includes(cfg[key]))out.push(key+' = '+JSON.stringify(cfg[key]));
  }
  pick('language',['en','ru','English','Russian','english','russian','en-US','ru-RU']);
  pick('outputStyle',['Default','Explanatory','Learning']);
  pick('alwaysThinkingEnabled');
  pick('editor.tabSize',[1,2,3,4,5,6,7,8]);
  for(const key of ['editor.insertSpaces','editor.formatOnSave','files.trimTrailingWhitespace','files.insertFinalNewline'])pick(key);
  pick('files.eol',['\n','\r\n','auto']);
  return out.join('\n');
}

window.agentImport=({id,request,state,root,el,button,activity})=>{
  el(root,'p','Выберите заметку Markdown, текст или настройки JSON. Для JSON доступны язык, стиль ответа, режим размышления и параметры редактора. Прочие поля исключаются.');
  el(root,'p','Сохранится отдельная заметка проекта. Права и настройки bfg останутся прежними.');
  el(root,'p',state.url+' · '+state.binding[1]);
  const input=el(el(root,'label','Файл для импорта'),'input');
  input.type='file';input.accept='.md,.mdc,.txt,.json';input.style.maxWidth='100%';
  const warning=el(root,'p','','warn');
  warning.setAttribute('role','alert');
  const review=el(root,'div');
  review.hidden=true;
  const title=el(el(review,'label','Название заметки'),'input');
  title.maxLength=200;
  const body=el(el(review,'label','Что сохранить в памяти'),'textarea');
  body.rows=8;body.spellcheck=false;
  el(review,'p','Оставьте только нужные строки. Удалите ключи, пароли и личные данные.');
  const ack=el(review,'label','','remember');
  const confirm=el(ack,'input');
  confirm.type='checkbox';
  ack.append('Текст проверен, разрешаю импорт');
  const submit=button(review,'Сохранить заметку',async()=>{
    if(activity.busy||submit.disabled||!confirm.checked)return;
    activity.busy=true;
    const controls=[input,title,body,confirm,submit];
    for(const node of controls)node.disabled=true;
    try{
      const data=await request({id,solution:state.binding[0],server:state.url,confirm:true,
        title:title.value.trim(),body:body.value},undefined,'agent-import');
      if(!data.id)throw Error();
      const done=el(root,'p','Заметка проверена в ZeroAIMemory · n:'+data.id,'ok');
      done.setAttribute('role','status');
      done.tabIndex=-1;
      input.value='';
      reset();
      done.focus();
    }catch{
      warning.textContent='Не удалось подтвердить импорт. Проверьте текст, подключение и право записи. Повтор с тем же текстом и названием безопасен.';
    }finally{
      activity.busy=false;
      for(const node of controls)node.disabled=false;
      confirm.checked=false;submit.disabled=true;
    }
  });
  let revision=0;
  function reset(){
    revision++;
    title.value=body.value=warning.textContent='';
    review.hidden=submit.disabled=true;
    confirm.checked=false;
  }
  function check(event){
    if(event?.target!==confirm)confirm.checked=false;
    const tooLong=new TextEncoder().encode(body.value).length>32768||body.value.replace(/\n$/,'').split('\n').length>2048;
    warning.textContent=tooLong?'Сократите текст до 32 КиБ и 2048 строк.':'';
    submit.disabled=tooLong||!confirm.checked||!title.value.trim()||!body.value.trim();
  }
  title.oninput=body.oninput=confirm.onchange=check;
  input.onchange=async()=>{
    reset();
    const version=revision;
    const file=input.files[0];
    if(!file)return;
    const json=/\.json$/i.test(file.name);
    try{
      if(file.size>1048576||!/\.(mdc?|txt|json)$/i.test(file.name))throw Error();
      const text=new TextDecoder('utf-8',{fatal:true}).decode(await file.arrayBuffer());
      if(version!==revision||!root.isConnected)return;
      if(!text.trim()||text.includes('\0'))throw Error();
      const value=json?settings(text):text;
      if(!value){warning.textContent='В этом JSON нет поддерживаемых настроек.';return}
      title.value=json?'Настройки другого агента':'Заметки другого агента';
      body.value=value;
      review.hidden=false;
      check();
    }catch{
      if(version===revision)warning.textContent='Нужен файл Markdown, текст или корректный JSON в UTF-8 до 1 МиБ.';
    }
  };
};
