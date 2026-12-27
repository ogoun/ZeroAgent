const limit=8192;
const invalid='Выберите непустой текст UTF-8 или CSV до 1 МиБ. Вложение должно уместиться в 8 КиБ.';

// Offsets are UTF-16 indices for slice(). Check the UTF-8 limit separately.
// Keep CRLF and any missing final newline exactly as in the selected file.
export function lines(text,preview=false){
  const ends=[0];
  for(let i=0;i<text.length;i++){
    if(text[i]==='\r'&&text[i+1]==='\n')i++;
    if(text[i]==='\r'||text[i]==='\n')ends.push(i+1);
  }
  if(ends.at(-1)!==text.length)ends.push(text.length);
  const count=ends.length-1,bytes=s=>new TextEncoder().encode(s).length;
  if(!preview&&count===1&&bytes(text)>limit)throw new Error('В файле одна строка длиннее 8 КиБ. Выберите более короткий текст.');
  function select(first,last=first){
    if(!Number.isInteger(first)||!Number.isInteger(last)||first<1||last>count||last<first)
      throw new Error('Выберите строки от 1 до '+count+'.');
    const data=text.slice(ends[first-1],ends[last]);
    if(data.length>limit||bytes(data)>limit)throw new Error('Больше 8 КиБ. Выберите меньше строк.');
    if(!data.trim())throw new Error('Здесь только пустые строки.');
    return {text:data,suffix:'lines-'+first+(first===last?'':'-'+last)+'.txt'};
  }
  function find(phrase,fold=false){
    if(!phrase||/[\r\n]/.test(phrase))return [];
    const matches=[];
    let line=1;
    const literal=fold?new RegExp(phrase.replace(/[.*+?^$()|[\]\\]/g,'\\$&'),'giu'):null;
    function locate(start){
      if(!literal)return text.indexOf(phrase,start);
      literal.lastIndex=start;
      return literal.exec(text)?.index??-1;
    }
    for(let i=locate(0);i>=0;i=locate(ends[line])){
      while(ends[line]<=i)line++;
      matches.push(line);
    }
    return matches;
  }
  return {count,select,find,span:i=>[ends[i-1],ends[i]]};
}

function choose(file,source,csv,line){
  return new Promise(resolve=>{
    function add(parent,tag,text='',cls=''){
      const el=document.createElement(tag);
      el.className=cls;el.textContent=text;parent.append(el);return el;
    }
    const d=add(document.body,'dialog','','palette excerpts');
    d.setAttribute('aria-label',csv?'Вложение CSV':'Фрагмент файла');
    add(d,'h3',csv?'CSV · '+source.count+' строк данных':file.name);
    if(!csv)add(d,'p','Строк в файле '+source.count+'. В задачу попадёт только фрагмент из предпросмотра. Для поиска числа введите = и число.');
    else add(d,'p','Пусто — сводка. Строки с 1 или точное значение ячейки после =. Заголовок добавится сам.');
    const label=add(d,'label',csv?'Строки данных или значение':'Номер строки, диапазон или поиск по тексту');
    const field=add(label,'input');
    field.placeholder=csv?'7, 10-15 или =Москва':'7, 10-15 или фраза';
    field.autocomplete='off';
    field.maxLength=129;
    const nav=add(d,'div','','excerpts-nav');
    const back=add(nav,'button','←'),next=add(nav,'button','→');
    back.ariaLabel='Предыдущее совпадение';
    next.ariaLabel='Следующее совпадение';
    const position=add(nav,'span');
    position.setAttribute('role','status');
    const range=add(d,'p','','excerpt-info');
    const view=add(add(d,'section','','attachment'),'pre');
    view.setAttribute('aria-live','polite');
    const buttons=add(d,'div','','buttons');
    const cancel=add(buttons,'button','Отмена');
    const ok=add(buttons,'button','','primary');
    let value=null,hits=[],index=0,query,match,search;
    function render(){
      nav.hidden=!search||!hits.length;
      back.disabled=index===0;
      next.disabled=index+1>=hits.length;
      position.textContent=hits.length?'Строка '+hits[index]+' · '+(index+1)+' из '+hits.length:'';
      range.textContent='';
      ok.textContent=csv&&!query?'Приложить сводку':'Приложить строки';
      try{
        if(search&&!hits.length)throw new Error('Нет совпадений. Поиск учитывает регистр.');
        const {suffix,text}=csv?source.select(query):search?source.select(hits[index]):
          source.select(Number(match?.[1]),Number(match?.[2]??match?.[1]));
        const name=file.name+'.'+suffix;
        const encoder=new TextEncoder();
        value={name:encoder.encode(name).length<=255?name:(csv?'csv-':'')+suffix,text};
        range.textContent=encoder.encode(text).length+' Б из 8192 Б';
        view.textContent=text;
      }catch(e){value=null;view.textContent=e.message}
      ok.disabled=!value;
    }
    field.oninput=()=>{
      query=field.value.startsWith('=')?field.value:field.value.trim();
      match=/^([1-9]\d*)(?:-([1-9]\d*))?$/.exec(query);
      search=!csv&&!!query&&!match;
      hits=search?source.find(query.startsWith('=')?query.slice(1):query):[];
      index=0;
      render();
    };
    back.onclick=()=>{index--;render()};
    next.onclick=()=>{index++;render()};
    field.onkeydown=e=>{
      if(e.isComposing)return;
      if(e.key==='Enter'){e.preventDefault();ok.click()}
      if(e.key==='ArrowDown'&&!next.disabled){e.preventDefault();next.click()}
      if(e.key==='ArrowUp'&&!back.disabled){e.preventDefault();back.click()}
    };
    if(!csv)field.value=line?String(line):'1-'+(file.size<=limit?source.count:Math.min(10,source.count));
    field.oninput();
    cancel.onclick=()=>d.close();
    ok.onclick=()=>d.close('ok');
    d.onclose=()=>{d.remove();resolve(d.returnValue==='ok'?value:null)};
    d.showModal();
    field.focus();
    field.select();
  });
}

export async function prepare(file,loadModule,line){
  const large=file.size>limit;
  if(!file.size||file.size>1048576)throw new Error(invalid);
  let text;
  try{text=new TextDecoder('utf-8',{fatal:true}).decode(await file.arrayBuffer())}
  catch{throw new Error(invalid)}
  if(!text.trim()||/[\x00-\x08\x0b\x0c\x0e-\x1f\x7f-\x9f]/.test(text))throw new Error(invalid);
  if(!large && line===undefined)return {name:file.name,text};
  const csv=line===undefined && /\.csv$/i.test(file.name);
  return choose(file,csv?(await loadModule('csv'))(text):lines(text),csv,line);
}

if(typeof window!=='undefined'){
  const css=document.createElement('link');
  css.rel='stylesheet';
  css.href='./attachment.css';
  document.head.append(css);
  window.attachment=prepare;
  prepare.lines=lines;
}
