import {el,readOnlyNote,settingsLinks} from './viewMode.js';
// The server supplies a fixed set of fields. Actions never come from settings values.
window.settings=async (id,request,send,act,loadModule,connect=false,current=()=>true)=>{
  const load=params=>request(params,undefined,'settings');
  if(send===null)return (await loadModule('operators'))(null,id,request,el,loadModule);
  const data=await load(id);
  if(!current())return;

  const d=el(document.body,'dialog','','palette prefs');
  d.onclose=()=>d.remove();
  d.setAttribute('aria-label','Настройки');
  const top=el(d,'header');
  el(top,'h2','Настройки');
  const close=el(top,'button','×');
  close.setAttribute('aria-label','Закрыть настройки');
  close.onclick=()=>d.close();
  const note=el(d,'p',data.error||data.note);
  let connectPort;
  if(!data.error){
    if(data.broken)note.textContent='Ошибка чтения настроек. Сохраните их заново.';

    const actions=el(d,'div','','prefs-actions');
    const buttons=(box,items)=>{
      for(const [name,command,cls] of items)el(box,'button',name,cls).onclick=()=>{d.close();send(command)};
    };
    if(!act)el(d,'p',readOnlyNote);
    buttons(actions,settingsLinks(act));
    const panel=(nav,title,name)=>{
      el(nav,'button',title).onclick=()=>loadModule(name).then(show=>show(d,id,request,el,loadModule)).catch(()=>note.textContent='Откройте настройки заново.');
    };
    panel(actions,'Узлы','operators');
    const edit=el(actions,'button','Изменить');
    edit.hidden=!act;
    const bar=el(d,'footer','','prefs-actions');
    bar.hidden=true;
    const save=el(bar,'button','Применить','primary'),reset=el(bar,'button','Сбросить'),cancel=el(bar,'button','Отмена');
    const label=el(bar,'label'),remember=el(label,'input');
    remember.type='checkbox';remember.checked=data.remember;
    label.append('Запомнить для следующих запусков');
    const status=el(bar,'span');
    status.setAttribute('role','alert');
    const list=el(d,'div','','prefs-list');
    const inputs=[];
    const nativeRows=[];
    const providerKey='web.search.provider';
    let search={value:data.values[providerKey]};
    const updateSearch=()=>{
      for(const row of nativeRows)row.hidden=(search.value||data.searchBase)!=='native';
    };
    for(const [name,rows] of data.groups){
      const section=el(list,'details');
      section.open=['Проект','ZeroAIMemory','Модели'].includes(name);
      el(section,'summary',name);
      for(const [title,value,[source,key]] of rows){
        const line=el(section,'div');
        el(line,'span',title);
        el(line,'strong',value);
        el(line,'small',source);
        const provider=key===providerKey;
        const option=!provider&&key?.startsWith('web.search.');
        if(option)nativeRows.push(line);
        if(key==='context.text_replies')el(section,'p',data.tip);
        if(!key||!act)continue;
        const choices=provider?data.providers:key==='advisor.endpoint'?data.advisors:
          (option||/(\.robots|\.enabled|_replies|_history|\.tool_search)$/.test(key))&&data.flags;
        const input=el(line,choices?'select':'input');
        if(choices){
          for(const [v,text] of choices)el(input,'option',text).value=v;
          if(provider){
            search=input;
            input.onchange=updateSearch;
            el(section,'p',data.searchNote);
          }
          if(key==='advisor.endpoint')el(section,'p',data.advice);
        }else{
          input.placeholder=value;
          input.inputMode='decimal';
          input.maxLength=24;
        }
        input.setAttribute('aria-label',title);
        input.value=data.values[key]||'';
        input.hidden=true;
        inputs.push([input,key]);
        if(key==='ui.llama_port'){
          connectPort=()=>{edit.click();input.focus()};
          const button=el(section,'button','Проверить llama.cpp');
          button.hidden=true;
          edit.addEventListener('click',()=>button.hidden=false);
          input.oninput=()=>status.textContent='';
          button.onclick=async()=>{
            button.disabled=save.disabled=true;
            status.textContent='Проверяем…';
            const port=input.value;
            try{
              const v=await load({id,port});
              if(input.value===port)status.textContent=v.note;
            }catch{status.textContent='Откройте настройки заново.'}
            finally{button.disabled=save.disabled=false}
          };
        }
      }
      if(name==='Проект'){
        const nav=el(section,'nav','','prefs-actions');
        panel(nav,'Правила и инструкции','policyView');
        panel(nav,'Журнал доступа','auditView');
        if(act)panel(nav,'Шаблоны задач','templates');
        buttons(nav,[['Установить навык','/packs'],['Копии журнала','/backups'],['Сохранить режим','/mode save'],['Отозвать доверие','/untrust']]);
      }
      if(act&&name==='Модели')buttons(el(section,'nav','','prefs-actions'),data.models.map(([id,text])=>[text,'/model '+id]));
      if(name==='Навыки и MCP'){
        const nav=el(section,'nav','','prefs-actions'),button=el(nav,'button','Показать состав');
        let page=0;
        button.onclick=async()=>{
          button.disabled=true;
          try{
            const v=await load({id,page});
            for(const [title,value,detail] of v.items){
              const row=el(section,'div');
              el(row,'span',title);el(row,'strong',value);el(row,'small',detail);
            }
            if(v.more){
              page++;button.textContent='Ещё';section.append(nav);
            }else nav.remove();
          }catch{status.textContent='Откройте настройки заново.'}
          finally{button.disabled=false}
        };
      }
      if(name==='ZeroAIMemory'){
        const nav=el(section,'nav','','prefs-actions');
        panel(nav,'Вики кода','wiki');
        if(!act)continue;
        buttons(nav,[['Подсказки','/memory hints'],['Только чтение','/memory read'],['Полный доступ','/memory full'],['Отключить','/memory off']]);
        buttons(nav,[['Обновить карту','/memory sync'],['Автообновление карты','/memory sync auto'],['Остановить обновления','/memory sync off']]);
      }
    }
    updateSearch();
    remember.onchange=()=>{
      note.textContent=data.editNote+' '+(remember.checked?data.keepNote:data.sessionNote);
    };
    edit.onclick=()=>{
      actions.hidden=true;bar.hidden=false;
      for(const nav of list.querySelectorAll('nav'))nav.hidden=true;
      remember.onchange();
      for(const [input] of inputs)input.hidden=false;
      for(const s of list.children)s.open=!!s.querySelector('input,select');
    };
    cancel.onclick=()=>d.close();
    reset.onclick=()=>{
      for(const [input] of inputs)input.value='';
      updateSearch();
      status.textContent='Нажмите «Применить» для сброса.';
    };
    save.onclick=async()=>{
      const values={};
      for(const [input,key] of inputs){
        const v=input.value.trim().replace(',','.');
        if(v)values[key]=v;
      }
      save.disabled=true;
      try{
        const result=await load({id,values,remember:remember.checked});
        if(result.ok)d.close();
        else status.textContent=result.error;
      }catch{status.textContent='Откройте настройки заново.'}
      finally{save.disabled=false}
    };
  }
  d.showModal();
  if(connect)connectPort?.();
};
