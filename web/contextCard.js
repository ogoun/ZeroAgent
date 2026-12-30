// The link origin is only available after the local, run-bound session check.
// Never interpret titles, refs, or strings in the answer as URLs.
export function contextCard(node,info){
  const {run,facts,sources=[],solution}=info;
  const m=facts?.memory;
  if(!m)return;
  const add=(tag,text)=>{
    const el=document.createElement(tag);el.textContent=text;node.append(el);return el;
  };
  if(sources.length){
    add('b','Из памяти в контекст · '+sources.length);
    if(solution)add('small','Проект · '+solution);
    add('small','До 20 записей после отбора. Модель могла использовать только часть.');
    for(const s of sources){
      const label=s.title||s.id;
      const age=Number.isSafeInteger(s.age)?' · дней на момент запроса · '+s.age:'';
      add('div',label+age);
      if(label!==s.id)add('small',s.id);
    }
  }
  if(m.snapshot||m.recorded||m.queued){
    add('b','Сохранение в ZeroAIMemory');
    if(m.snapshot)add('div','Снимок сеанса принят');
    if(m.task_saved)add('div','Задача записана или обновлена');
    if(m.recorded)add('div','Подтверждённые записи · '+m.recorded);
    if(m.queued)add('div','Передано в очередь · '+m.queued);
  }
  if(node.openSource&&run)add('button','История памяти').onclick=()=>node.openSource({run,history:true,sources});
}
export function sourceLinks(container,url,sources){
  if(!Array.isArray(sources))return;
  for(const s of sources){
    if(!/^[nicrptkwq]:[0-9A-HJKMNP-TV-Z]{26}$/.test(s.id))continue;
    const dest=new URL(url.href);dest.hash='/source/'+encodeURIComponent(s.id);
    const link=document.createElement('a');
    link.textContent=(s.title||s.id)+' ↗';link.title=s.id;
    link.href=dest.href;link.target='_blank';link.rel='noopener noreferrer';
    link.style.display='block';container.append(link);
  }
}
