// Parameters are literal strings. There is deliberately no command or send callback.
window.templates=async (parent,id,request,el)=>{
  const load=(action,fields)=>request({action,id,...fields},undefined,'templates');
  if(!parent.open||document.querySelector('.templates'))return;
  if(!document.getElementById('templates-css')){
    const css=el(document.head,'link');
    css.id='templates-css';css.rel='stylesheet';css.href='./templates.css';
  }
  const dialog=el(document.body,'dialog','','palette prefs templates');
  dialog.setAttribute('aria-label',"Task templates");
  dialog.onclose=()=>dialog.remove();
  dialog.onkeydown=e=>{
    e.stopPropagation();
    if(!decision.hidden&&!e.isComposing&&!e.repeat&&!e.altKey&&!e.ctrlKey&&!e.metaKey&&/^[yn]$/i.test(e.key)){
      e.preventDefault();
      (e.key.toLowerCase()==='y'?yes:no).click();
    }
  };
  const top=el(dialog,'header');
  el(top,'h2',"Task templates");
  const close=el(top,'button','×');
  close.setAttribute('aria-label',"Close templates");
  close.onclick=()=>dialog.close();
  el(dialog,'p',"Templates for this folder are stored unencrypted in your profile. Keep keys and passwords out of templates.");
  const field=(root,tag,title)=>{
    const label=el(root,'label',title);
    const input=el(label,tag);
    input.autocomplete='off';
    return input;
  };
  const editor=el(dialog,'fieldset');
  const list=field(editor,'select',"My templates");
  const name=field(editor,'input',"Name");
  name.maxLength=64;
  const text=field(editor,'textarea',"Task text");
  text.rows=5;
  text.placeholder="Example: Review changes in {{folder}} and suggest tests.";
  el(editor,'small',"Use {{name}} for a placeholder. Field values are never saved.");
  const bar=el(editor,'nav','','prefs-actions');
  const save=el(bar,'button',"Save"),remove=el(bar,'button',"Remove");
  const fields=el(editor,'div');
  const insert=el(editor,'button',"Insert into task",'primary');
  const status=el(dialog,'p');
  status.setAttribute('role','status');
  const decision=el(dialog,'nav','','prefs-actions');
  const no=el(decision,'button',"No (N)"),yes=el(decision,'button',"Yes (y)");
  decision.hidden=true;
  const error="Reopen settings. The project or the list may have changed.";
  const params=/\{\{\s*([\p{L}\d_][\p{L}\d_ -]{0,47}?)\s*\}\}/gu;
  const slots=new Map();
  let rev,items;
  function showFields(){
    const keys=new Set([...text.value.matchAll(params)].map(m=>m[1]));
    if(keys.size>16){status.textContent="Use up to 16 distinct placeholders.";insert.disabled=save.disabled=true;return}
    insert.disabled=save.disabled=false;
    const values=new Map([...slots].map(([key,node])=>[key,node.value]));
    slots.clear();
    fields.replaceChildren();
    for(const key of keys){
      const input=field(fields,'input',key);
      input.value=values.get(key)||'';
      input.maxLength=1024;
      slots.set(key,input);
    }
    status.textContent='';
  }
  function select(){
    name.value=list.value;
    text.value=items[list.value]||'';
    remove.disabled=!list.value;
    slots.clear();
    showFields();
  }
  function refresh(data,key=''){
    ({items,rev}=data);
    list.replaceChildren();
    el(list,'option',"New template").value='';
    for(const title of Object.keys(items))el(list,'option',title).value=title;
    list.value=key;
    select();
    editor.disabled=false;
  }
  list.onchange=select;
  text.oninput=showFields;
  const valid=body=>{
    if(!body.trim()||/^[/@]/.test(body.trimStart())||/[\0-\x08\x0b-\x1f\x7f]/.test(body)){
      status.textContent="Enter a task without a leading command.";
      return false;
    }
    return true;
  };
  async function commit(action,key,body){
    editor.disabled=true;
    decision.hidden=true;
    try{
      const data=await load(action,{name:key,text:body,rev});
      refresh(data,action==='save'?key:'');
      status.textContent=action==='save'?"Template saved.":"Template deleted.";
    }catch{status.textContent=error;editor.disabled=false}
  }
  function confirm(message,next){
    editor.disabled=true;
    status.textContent=message+' [y/N]';
    decision.hidden=false;
    no.onclick=()=>{decision.hidden=true;editor.disabled=false;status.textContent=''};
    yes.onclick=next;
    no.focus();
  }
  save.onclick=()=>{
    const key=name.value.trim(),body=text.value;
    if(!key){status.textContent="Enter a name.";name.focus();return}
    if(!valid(body))return;
    if(new TextEncoder().encode(body).length>4096){status.textContent="Template exceeds 4 KiB.";return}
    const updated={...items,[key]:body};
    if(Object.keys(updated).length>16||new TextEncoder().encode(JSON.stringify(updated)).length>32768){
      status.textContent="Each folder supports up to 16 templates totaling 32 KiB.";return;
    }
    const write=()=>commit('save',key,body);
    if(Object.hasOwn(items,key))confirm("Replace “"+key+'»?',write);
    else write();
  };
  remove.onclick=()=>confirm("Delete \""+list.value+'»?',()=>commit('remove',list.value));
  insert.onclick=async()=>{
    for(const [key,input] of slots){
      if(!input.value.trim()){status.textContent="Fill in “"+key+'».';input.focus();return}
    }
    const body=text.value.replace(params,(_,key)=>slots.get(key).value);
    if(!valid(body))return;
    editor.disabled=true;
    try{
      const current=await load('list');
      if(!dialog.open||!parent.open||current.rev!==rev)throw Error();
      const input=document.querySelector("textarea[aria-label=\"Task\"]");
      const value=input.value?input.value+'\n'+body:body;
      if(!valid(value))return;
      if(value.length>32768){status.textContent="Shorten the task text.";return}
      parent.close();
      dialog.close();
      input.value=value;
      input.dispatchEvent(new Event('input',{bubbles:true}));
      input.focus();
    }catch{status.textContent=error}
    finally{editor.disabled=false}
  };
  editor.disabled=true;
  dialog.showModal();
  try{refresh(await load('list'))}catch{status.textContent=error}
}
