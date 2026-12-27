// An explicit local-only browser session. Keep the transcript out of all API requests.
window.dictation=(id,_,draft)=>{
  if(!draft(id)||document.querySelector('.dictation'))return;
  const el=(parent,tag,text='')=>{
    const node=document.createElement(tag);
    node.textContent=text;
    parent.append(node);
    return node;
  };
  if(!document.getElementById('dictation-style')){
    const css=el(document.head,'link');
    css.id='dictation-style';css.rel='stylesheet';css.href='./dictation.css';
  }
  const dialog=el(document.body,'dialog');
  dialog.className='palette dictation';
  dialog.setAttribute('aria-label','Диктовка');
  dialog.onkeydown=e=>e.stopPropagation();
  const top=el(dialog,'div');
  el(top,'h2','Диктовка');
  const close=el(top,'button','×');
  close.setAttribute('aria-label','Закрыть диктовку');
  close.onclick=()=>dialog.close();
  el(dialog,'p','Распознавание только на этом устройстве. Проверьте текст перед вставкой. Отправка вручную.');
  const lang=el(el(dialog,'label','Язык речи'),'select');
  for(const [code,name] of [['ru-RU','Русский'],['en-US','English (US)'],['de-DE','Deutsch'],['fr-FR','Français'],['es-ES','Español']]){
    el(lang,'option',name).value=code;
  }
  const controls=el(dialog,'div');
  const start=el(controls,'button','Начать');
  const stop=el(controls,'button','Остановить');
  const status=el(dialog,'p');
  status.setAttribute('role','status');
  const pack=el(dialog,'button');
  pack.hidden=true;
  const preview=el(dialog,'textarea');
  preview.setAttribute('aria-label','Распознанный текст');
  preview.rows=5;
  preview.maxLength=32768;
  preview.spellcheck=false;
  preview.autocomplete='off';
  preview.placeholder='Здесь появится текст';
  const insert=el(dialog,'button','Вставить в задачу');
  insert.className='primary';

  const Recognition=window.SpeechRecognition||window.webkitSpeechRecognition;
  const missing='Браузер не подтвердил локальное распознавание. Введите текст с клавиатуры.';
  let version=0,ready=false,current=null,timer;
  function refresh(){
    start.disabled=!!current||!ready;
    stop.disabled=!current;
    lang.disabled=preview.readOnly=!!current;
    insert.disabled=!!current||!preview.value.trim();
  }
  async function check(){
    const token=++version;
    pack.hidden=true;
    ready=false;
    refresh();
    status.textContent='Проверяю язык на устройстве…';
    try{
      if(!window.isSecureContext||typeof Recognition?.available!=='function'||!('processLocally' in new Recognition()))throw Error();
      const state=await Recognition.available({langs:[lang.value],processLocally:true});
      if(!dialog.open||version!==token)return;
      ready=state==='available';
      if(state==='downloadable'&&typeof Recognition.install==='function'){
        status.textContent='Нужен языковой пакет. Браузер скачает его из интернета.';
        pack.textContent='Скачать языковой пакет';
        pack.hidden=false;
        pack.onclick=async()=>{
          pack.hidden=lang.disabled=true;
          status.textContent='Установка пакета…';
          let ok=false;
          try{ok=await Recognition.install({langs:[lang.value],processLocally:true})}catch{}
          if(!dialog.open||version!==token)return;
          lang.disabled=false;
          if(ok)check();
          else status.textContent='Установка не удалась. Проверьте настройки браузера.';
        };
      }else if(state==='downloading'){
        status.textContent='Языковой пакет загружается.';
        pack.textContent='Проверить готовность';
        pack.hidden=false;
        pack.onclick=check;
      }else status.textContent=ready?'Нажмите «Начать» и произнесите фразу.':
        'Локальное распознавание для этого языка недоступно.';
    }catch{if(version===token)status.textContent=missing}
    refresh();
  }
  function finish(message,abort=true){
    clearTimeout(timer);
    const previous=current;
    current=null;
    if(previous&&abort)try{previous.abort()}catch{}
    status.textContent=message;
    refresh();
  }
  start.onclick=()=>{
    if(!ready||current||!dialog.open||!draft(id)||document.hidden)return;
    try{
      const rec=new Recognition();
      if(!('processLocally' in rec))throw Error();
      rec.lang=lang.value;
      rec.processLocally=true;
      rec.continuous=false;
      rec.interimResults=false;
      if(rec.processLocally!==true)throw Error();
      let heard=false;
      rec.onresult=e=>{
        if(current!==rec||!dialog.open||document.hidden)return;
        for(let i=e.resultIndex;i<e.results.length;i++){
          const result=e.results[i];
          if(!result.isFinal)continue;
          const text=result[0].transcript.trim();
          if(!text)continue;
          const value=preview.value+(preview.value?' ':'')+text;
          if(value.length>32768)return finish('Сократите текст и повторите фразу.');
          preview.value=value;
          heard=true;
        }
      };
      rec.onerror=e=>{
        if(current!==rec)return;
        finish(e.error==='not-allowed'||e.error==='service-not-allowed'?'Доступ к микрофону или распознаванию запрещён.':
          e.error==='no-speech'?'Речь не обнаружена. Повторите фразу.':'Распознать речь на устройстве не удалось.');
      };
      rec.onend=()=>{
        if(current===rec)finish(heard?'Проверьте текст или добавьте ещё фразу.':'Речь не обнаружена.',false);
      };
      current=rec;
      refresh();
      status.textContent='Слушаю…';
      timer=setTimeout(()=>finish('Время записи истекло.'),60000);
      rec.start();
    }catch{finish(missing)}
  };
  stop.onclick=()=>{
    if(!current)return;
    stop.disabled=true;
    status.textContent='Завершаю распознавание…';
    clearTimeout(timer);
    timer=setTimeout(()=>finish('Запись остановлена.'),5000);
    try{current.stop()}catch{finish('Запись остановлена.')}
  };
  const cancel=()=>{if(current)finish('Диктовка прервана.')};
  const hide=()=>{if(document.hidden)cancel()};
  dialog.onclose=()=>{
    version++;
    cancel();
    document.removeEventListener('visibilitychange',hide);
    window.removeEventListener('pagehide',cancel);
    dialog.remove();
  };
  lang.onchange=check;
  preview.oninput=refresh;
  insert.onclick=()=>{
    const input=draft(id);
    if(!input){status.textContent='Задача изменилась. Скопируйте текст и закройте окно.';return}
    const body=preview.value.trim();
    const value=input.value?input.value+'\n'+body:body;
    if(current||!body)return;
    if(/^[/@]/.test(body)||/^[/@]/.test(value.trimStart())||/[\0-\x08\x0b-\x1f\x7f]/.test(value)){
      status.textContent='Введите текст без команд в начале.';
      return;
    }
    if(value.length>32768){status.textContent='Сократите текст задачи.';return}
    dialog.close();
    input.value=value;
    input.dispatchEvent(new Event('input',{bubbles:true}));
    input.focus();
  };
  document.addEventListener('visibilitychange',hide);
  window.addEventListener('pagehide',cancel);
  dialog.showModal();
  check();
};
