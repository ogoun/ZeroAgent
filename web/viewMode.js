// Shared by the settings and operator panels. Keep navigation separate from edits.
export function el(parent,tag,text='',cls=''){
    const node=document.createElement(tag);
    node.textContent=text;node.className=cls;
    parent.append(node);return node;
  }
export const readOnlyNote='Во время задачи настройки доступны для просмотра.';
export function settingsLinks(editable){
  const read=[
    ['Очередь памяти','/memory queue'],['Состояние памяти','/memory status'],
    ['История памяти','/memory activity'],['Ресурсы','/resources']
  ];
  return editable?[['Память','/memory setup','primary'],['Решение проекта','/memory bind'],...read,['Доверие','/trust']]:read;
}
export function nodeAddress(main,node){
    const address=el(main,'div',node.address?'IP · ':'IP появится при следующем подключении','node-ip');
    if(node.address)el(address,'span',node.address);
    address.title='IP последнего подключения Оператора. За NAT может отображаться адрес шлюза.';
}
export function jobState(access,node,stamp){
  if(node.job){
    const {state,id,result_at}=node.job;
    const label=({issued:'Ожидаем результат',queued:'В очереди',completed:'Завершено',failed:'Ошибка',unsupported:'Недоступно',denied:'Отклонено узлом'})[state]||'Исход неизвестен';
    el(access,'span',[id?'Задание #'+id:'Задание',label,result_at&&stamp(result_at)].filter(Boolean).join(' · '),'node-job');
  }
}
export const controls=box=>{
    const row=el(box,'div','','prefs-actions');
    row.style.alignItems='center';
    return row;
  };
export const button=(row,label,fn,primary=false)=>{
    const b=el(row,'button',label,primary?'primary':'');
    b.onclick=fn;return b;
  };
export function receiverStatus(tools,listen){
  el(tools,'span',readOnlyNote);
  if(listen)el(tools,'span','Приём включён · '+listen);
}
