// Keep the report draft local until the user checks the current text.
window.reportReview=({id,request,state,root:report,el,button,answer,activity})=>{
  el(report,'p',state.url+' · '+state.binding[1]);
  const name=el(el(report,'label','Заголовок отчёта'),'input');
  name.maxLength=200;
  name.value=answer.title?[...answer.title].slice(0,200).join(''):'Итоги работы';
  const body=el(el(report,'label','Текст отчёта'),'textarea');
  body.rows=8;body.spellcheck=false;body.value=answer.text;
  const artifacts=answer.artifacts||[];
  el(report,'p',artifacts.length?'Проверьте текст и выбранные файлы на секреты. Сохранённый отчёт нельзя изменить.':'Проверьте текст на секреты. Вложения не отправляются. Сохранённый отчёт нельзя изменить.');
  const label=el(report,'label','','remember');
  const confirm=el(label,'input');
  confirm.type='checkbox';
  label.append(artifacts.length?'Текст и файлы проверены, разрешаю сохранить отчёт':'Текст проверен, разрешаю сохранить отчёт');
  const warning=el(report,'p','','warn');
  warning.setAttribute('role','alert');
  const submit=button(report,'Сохранить отчёт',async()=>{
    if(activity.busy||submit.disabled||!confirm.checked)return;
    activity.busy=true;
    for(const field of [name,body,confirm,submit])field.disabled=true;
    try{
      const result=await request({id,confirm:true,solution:state.binding[0],server:state.url,
        title:name.value.trim(),body:body.value,...(artifacts.length?{artifacts}:{})},undefined,'report');
      if(!result.id)throw Error();
      report.replaceChildren();
      el(report,'summary','p:'+result.id);
      if(result.url){
        const link=el(report,'a','Открыть отчёт в ZeroAIMemory');
        link.href=result.url;link.target='_blank';link.rel='noopener noreferrer';
        link.focus();
      }
    }catch{
      for(const field of [name,body,confirm,submit])field.disabled=false;
      warning.textContent='Не удалось подтвердить сохранение. Проверьте доступ, текст и ссылки. Повтор с тем же текстом и заголовком безопасен.';
    }finally{activity.busy=false}
  });
  function check(event){
    if(event?.target!==confirm)confirm.checked=false;
    const tooLong=new TextEncoder().encode(body.value).length>128*1024;
    warning.textContent=tooLong?'Текст отчёта превышает 128 КиБ. Сократите его.':'';
    submit.disabled=tooLong||!confirm.checked||!name.value.trim()||!body.value.trim();
  }
  name.oninput=body.oninput=confirm.onchange=check;
  check();
};
