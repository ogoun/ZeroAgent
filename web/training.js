import {lessons} from './lessons.js';

// The work UI stays mounted and inert behind a modal. No session, credentials,
// form values, URLs, custom elements or action handlers enter this view.
window.training = (source,trigger)=>{
  function add(parent,tag,text='',cls=''){
    const el=document.createElement(tag);
    el.className=cls;el.textContent=text;parent.append(el);return el;
  }
  function button(parent,text,click,cls=''){
    const b=add(parent,'button',text,cls);
    b.type='button';b.onclick=click;return b;
  }
  const screen=add(document.body,'dialog','','tutorial');
  screen.setAttribute('aria-label','Режим обучения');
  screen.ondrop=screen.ondragover=e=>e.preventDefault();
  const ui=add(screen,'div','','shell');
  const side=add(ui,'aside');
  side.append(source.querySelector('.brand').cloneNode(true));
  const nav=add(side,'nav');
  const veil=button(ui,'',()=>menu(false),'veil');
  veil.setAttribute('aria-label','Закрыть меню');
  const main=add(ui,'main','','workspace');
  const head=add(add(main,'div'),'header');
  const toggle=button(head,'☰',()=>menu(true),'toggle');
  toggle.setAttribute('aria-label','Меню');
  function menu(on){
    side.classList.toggle('open',on);veil.hidden=!on;
    if(on)nav.querySelector('button')?.focus({preventScroll:true});
    else if(toggle.offsetWidth)toggle.focus({preventScroll:true});
  }
  const guide=add(screen,'dialog','','palette lesson');
  guide.setAttribute('aria-labelledby','lesson-title');
  function show(key,trail=[]){
    const [title,summary,fields,links]=lessons[key];
    guide.replaceChildren();
    const header=add(guide,'header');
    if(trail.length)button(header,'←',()=>show(trail.at(-1),trail.slice(0,-1))).setAttribute('aria-label','Назад');
    add(header,'h2',title).id='lesson-title';
    const close=button(header,'×',()=>guide.close());
    close.setAttribute('aria-label','Закрыть');
    close.autofocus=true;
    add(guide,'p',summary);
    if(fields.length){
      const dl=add(guide,'dl');
      for(const [name,help,example] of fields){
        add(dl,'dt',name);
        const dd=add(dl,'dd',help);
        if(example)add(dd,'pre',example);
      }
    }
    for(const id of links)button(guide,lessons[id][0],()=>show(id,[...trail,key]),'learn-link');
    if(!guide.open)guide.showModal();
    guide.scrollTop=0;close.focus({preventScroll:true});
  }
  const topic=(root,key,label=lessons[key][0],cls='')=>button(root,label,()=>show(key),cls);
  for(const entry of source.querySelector('nav').children){
    if(entry.matches('h3')){add(nav,'h3',entry.textContent);continue}
    const item=entry.matches('div')?entry.querySelector('button'):entry;
    if(!item)continue;
    const key=item.dataset.guide||item.title;
    if(!Object.hasOwn(lessons,key))continue;
    const label=Array.from(item.childNodes).filter(n=>n.nodeType===3).map(n=>n.textContent).join('').trim();
    const b=topic(nav,key,label||lessons[key][0]);
    b.dataset.guide=key;
    const icon=item.querySelector('span');
    if(icon)b.prepend(icon.cloneNode(true));
  }
  topic(side,'appearance');
  topic(side,'/help',source.querySelector('.help').textContent,'help');
  const exit=button(side,'Режим обучения',()=>screen.close(),'learn-toggle');
  exit.role='switch';exit.setAttribute('aria-checked','true');
  exit.title='Вернуться в режим работы';
  topic(head,'nodes');topic(head,'/files',undefined,'path');
  topic(head,'/help','⌕ Ctrl K','shortcut');
  button(head,'Вернуться к работе',()=>screen.close(),'leave');
  const welcome=add(add(main,'section','','stream'),'div','','welcome');
  add(welcome,'div','ZeroAgent','eyebrow');
  add(welcome,'h1','Режим обучения');
  add(welcome,'p','Выбирайте пункты меню и изучайте поля на примерах. Здесь нельзя отправить команду или изменить настройки. Запущенные задачи продолжают работать.');
  const starters=add(welcome,'div','','starters');
  for(const key of ['threads','/utilities','/skills','/memory project','/schedule add','relay'])topic(starters,key);
  const bar=add(add(main,'footer'),'div','','practice');
  topic(bar,'compose');
  for(const key of ['attachments','permissions','/model','/memory status'])topic(bar,key);
  screen.onkeydown=e=>{
    e.stopPropagation();
    if(e.key==='Escape'&&!guide.open&&side.classList.contains('open')){
      e.preventDefault();menu(false);
    }
    if((e.metaKey||e.ctrlKey)&&e.key.toLowerCase()==='k'){e.preventDefault();show('/help')}
  };
  const dispose=()=>{guide.close();screen.close();screen.remove()};
  screen.onclose=()=>{dispose();trigger.focus({preventScroll:true})};
  screen.showModal();
  nav.scrollTop=source.querySelector('nav').scrollTop;
  menu(!!toggle.offsetWidth);
  return dispose;
};
