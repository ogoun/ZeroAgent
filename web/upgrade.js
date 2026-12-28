// The link and release version come only from the owner's authenticated backend.
window.upgrade=async (post,ready,attached,save,restore,error,lock)=>{
  const button=document.querySelector('header .upgrade');
  const api=(action,body)=>post({action,...body},undefined,'upgrade');
  const sleep=ms=>new Promise(resolve=>setTimeout(resolve,ms));
  let version,waiting=false,busy=false,sequence=0;
  const messages={
    projects:'Дождитесь завершения задач и ответьте на запросы в других проектах.',
    network:'Загрузка не удалась. Проверьте подключение к GitHub.',
    invalid:'Не удалось подтвердить подпись, версию или целостность пакета.',
    locked:'Файл bfg.exe занят другой программой. В Мониторе ресурсов Windows (resmon) откройте «ЦП → Связанные дескрипторы» и найдите bfg.exe. Закройте программу, которая держит файл, и повторите обновление.',
    storage:'Проверьте свободное место и права на папку bfg.',
    changed:'Файлы установки изменились. Перезапустите bfg.',
    terminal:'Закройте терминал узла и повторите обновление.'
  };
  const title='Установить обновление и перезапустить ZeroAgent';
  const reset=()=>{
    waiting=busy=false;
    button.disabled=false;
    button.hidden=!version;
    button.title=title+' '+version;
    button.setAttribute('aria-label',button.title);
    const label=document.createElement('span');
    label.textContent='Обновить до'+' ';
    button.replaceChildren('↑ ',label,version);
  };
  const show=(text,disable=true)=>{
    button.title=button.textContent=text;
    button.setAttribute('aria-label',text);
    button.disabled=disable;
  };
  const check=async()=>{
    if(busy||document.hidden)return;
    try{
      const data=await api('check');
      if(!busy&&!data.error){version=data.version;reset()}
    }catch{}
  };
  button.onclick=async()=>{
    if(waiting){sequence++;reset();return}
    if(busy||!version)return;
    error('');
    const ticket=++sequence;
    let locked=false;
    busy=true;
    const attachments='Отправьте или снимите вложения перед обновлением.';
    try{
      if(attached())throw Error(attachments);
      show('Загрузка обновления…');
      const staged=await api('prepare',{version});
      if(staged.error||!staged.ready)throw Error(messages[staged.error]);
      if(!ready()){
        waiting=true;
        show('После задачи · отменить',false);
        while(ticket===sequence&&waiting&&!ready())await sleep(300);
        if(ticket!==sequence||!waiting)return;
        waiting=false;
      }
      if(attached())throw Error(attachments);
      const id=ready();
      if(!id)throw Error();
      const draft=JSON.stringify(save());
      show('Установка…');
      locked=true;
      lock(true);
      const result=await api('restart',{version,id,draft});
      if(!result.cycle)throw Error(messages[result.error]);
      show('Перезапуск…');
      for(let n=0;n<280;n++){
        await sleep(500);
        try{
          const r=await fetch('/',{cache:'no-store',signal:AbortSignal.timeout(2000)});
          if(r.headers.get('x-bfg-cycle')===result.cycle){
            if(r.headers.get('x-bfg-version')!==version){
              try{sessionStorage.setItem('zeroagent.rollback',result.cycle)}catch{}
            }
            location.reload();
            return;
          }
        }catch{}
      }
      throw Error('Не удалось перезапустить. Проверьте терминал bfg.');
    }catch(e){
      if(locked)lock(false);
      error(e.message||'Не удалось завершить обновление. Попробуйте ещё раз.');
      reset();
    }
  };
  try{
    const saved=await api('restore');
    if(saved){
      const data=JSON.parse(saved);
      restore(data);
      try{
        if(sessionStorage.getItem('zeroagent.rollback')){
          sessionStorage.removeItem('zeroagent.rollback');
          error('Новая версия не запустилась. Возвращена предыдущая версия.');
        }
      }catch{}
    }
  }catch{return}
  await check();
  setInterval(check,3600000);
  document.addEventListener('visibilitychange',check);
};
