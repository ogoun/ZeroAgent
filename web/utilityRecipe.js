window.utilityRecipe=(d,add,back,publish,rows,current)=>{
  const form=add(d,'form');
  const cancel=add(form,'button','← К списку');
  cancel.type='button';
  cancel.onclick=back;
  const field=add(add(form,'label','Имя утилиты'),'input');
  field.autocomplete='off';
  field.maxLength=40;
  field.placeholder='tidy-lines';
  if(current){
    field.value=current.name;
    field.readOnly=true;
    add(form,'p','Текущая версия '+current.version+' · '+current.operations);
  }
  const info=add(form,'p');
  info.setAttribute('role','status');
  add(form,'p','Выберите до 12 шагов в порядке выполнения. Шаги можно повторять.');
  const ops=add(form,'div');
  ops.className='ops';
  const steps=add(form,'p');
  steps.className='steps';
  const undo=add(form,'button','Убрать последний шаг');
  undo.type='button';
  add(form,'p','После подтверждения bfg проверит два примера и сохранит утилиту в общей памяти. Доступна другим проектам с тем же аккаунтом.');
  if(current)add(form,'p','Новая версия заменит действующую во всех проектах. Предыдущая останется в истории.');
  const save=add(form,'button',current?'Проверить и заменить':'Проверить и опубликовать');
  save.className='primary';
  const sequence=current?[...current.steps]:[];
  const names={trim:'Обрезать пробелы',nonempty:'Убрать пустые строки',unique:'Убрать повторы',sort:'Сортировать',reverse:'Обратить порядок'};
  function render(){
    const valid=/^[a-z][a-z0-9-]{1,39}$/.test(field.value);
    const used=!current&&rows.some(row=>row.name===field.value);
    info.hidden=Boolean(current);
    info.textContent=used?'Имя уже занято.':valid?'Имя подходит.':'От 2 до 40 символов. Строчные латинские буквы, цифры и дефис, в начале буква.';
    steps.textContent=sequence.map(key=>names[key]).join(' → ')||'Шаги пока не выбраны';
    save.disabled=!valid||used||!sequence.length||current&&sequence.join()===current.steps.join();
    undo.disabled=!sequence.length;
    for(const child of ops.children)child.disabled=sequence.length>=12;
  }
  for(const [key,name] of Object.entries(names)){
    const b=add(ops,'button',name);
    b.type='button';
    b.onclick=()=>{sequence.push(key);render()};
  }
  undo.onclick=()=>{sequence.pop();render()};
  field.oninput=render;
  form.onsubmit=async e=>{
    e.preventDefault();
    if(save.disabled)return;
    const action=current?'replace '+current.name+'@'+current.pin:'publish '+field.value;
    const cmd='/utility '+action+' '+sequence.join(',');
    form.inert=true;
    try{await publish(cmd)}
    catch{form.inert=false;info.textContent='Не удалось передать команду.'}
  };
  render();
  return form;
};
