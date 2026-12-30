// Trusted form metadata is separate from task text. Expanding a native
// disclosure never answers the prompt, even on a replay after reconnect.
window.answerChoices=(root,choices,send)=>{
  function add(parent,tag,text){
    const el=document.createElement(tag);
    if(text)el.textContent=text;
    parent.append(el);
    return el;
  }
  function button(parent,label,answer){
    const b=add(parent,'button',label);
    b.type='button';
    b.onclick=()=>send(answer);
  }
  if(choices.auto || choices.unattended){
    root.classList.add('auto');
    const row=add(root,'details');
    add(row,'summary','Сменить режим · Без подтверждений…');
    add(row,'p','«Не спрашивать» разрешает это действие, локальную работу даже вне проекта и разовые операции на выбранных узлах. «Авто» ограничено проектом. Сохраняются проверки критичных действий и явные правила узлов, групп и проекта.');
    const group=add(row,'div');
    group.className='buttons';
    if(choices.unattended)button(group,'Не спрашивать до конца задачи','/mode unattended');
    if(choices.auto){
      button(group,'Авто до конца задачи','/mode auto');
      button(group,'Авто для этой папки','/mode auto save');
    }
  }else if(choices.previews){
    const pane=root.closest('.request');
    const date=new Intl.DateTimeFormat(document.documentElement.lang,{dateStyle:'medium',timeStyle:'medium'});
    choices.previews.forEach(({title,status,task,detail,run,source,at,action,alternate},i)=>{
      const number=String(i+1);
      const row=add(root,'details');
      const heading=add(row,'summary',number+'. ');
      add(heading,'span',title);
      const state=add(heading,'small');
      if(at!=null){
        const time=add(state,'time',date.format(at));
        time.dateTime=new Date(at).toISOString();
        state.append(' · ');
      }
      state.append(status);
      row.ontoggle=()=>{
        if(row.open && row.isConnected)
          pane.scrollTop+=row.getBoundingClientRect().top-pane.getBoundingClientRect().top-5;
      };
      if(detail)add(row,'small',detail);
      if(task)add(row,'p',task);
      if(run)add(add(row,'small','Запуск · '),'code',run);
      if(source)add(add(row,'small','Оригинал · '),'code',source);
      button(row,(action||choices.action)+' · '+number,number);
      if(alternate)button(row,alternate+' · '+number+'+',number+'+');
    });
  }else{
    choices.labels.forEach((label,i)=>{
      if(choices.numbered || (label.trim() && !['/pause','/exit'].includes(label.trim())))
        button(root,label,choices.numbered?String(i+1):label);
    });
  }
};
