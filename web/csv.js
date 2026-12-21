const limit=8192;
const badCSV='Нужен CSV с запятыми, строкой заголовков и одинаковым числом полей. Допустимо от 2 до 32 столбцов.';
const requireCSV=ok=>{if(!ok)throw new Error(badCSV)};

// CSV records can contain line breaks.
function* records(text,ends){
  let row=[],field='',quoted=false,closed=false;
  for(let i=0;i<text.length;i++){
    const c=text[i];
    if(quoted){
      if(c!=='"') field+=c;
      else if(text[i+1]==='"'){field+='"';i++}
      else {quoted=false;closed=true}
    }else if(c===','||c==='\n'||c==='\r'){
      row.push(field);field='';closed=false;
      requireCSV(row.length<=32);
      if(c!==','){
        if(c==='\r'&&text[i+1]==='\n')i++;
        ends?.push(i+1);
        yield row;row=[];
      }
    }else if(c==='"'&&!field&&!closed)quoted=true;
    else {
      requireCSV(!closed&&c!=='"');
      field+=c;
    }
  }
  requireCSV(!quoted);
  if(row.length||field||closed){ends?.push(text.length);yield [...row,field]}
}

// Avoid rounding long identifiers or interpreting locale-dependent numbers.
function number(value){
  if(!/^-?(?:0|[1-9]\d*)(?:\.\d+)?$/.test(value)||value.length>16)return null;
  const n=Number(value);
  return String(n)===value.replace(/(\.\d*?)0+$/,'$1').replace(/\.$/,'')?n:null;
}

export function table(text){
  const ends=[],it=records(text,ends),head=it.next().value;
  requireCSV(head?.length>=2&&head.length<=32);
  const names=head.map(s=>s.trim());
  requireCSV(names.every(s=>s&&s.length<=64&&!/[\r\n\t]/.test(s))&&new Set(names).size===names.length);
  const stats=names.map(()=>({empty:0,numeric:true,min:Infinity,max:-Infinity}));
  let count=0;
  for(const row of it){
    requireCSV(row.length===names.length);
    count++;
    row.forEach((value,i)=>{
      const s=stats[i],v=value.trim();
      if(!v){s.empty++;return}
      if(!s.numeric)return;
      const n=number(v);
      if(n===null)s.numeric=false;
      else {s.min=Math.min(s.min,n);s.max=Math.max(s.max,n)}
    });
  }
  requireCSV(count>0);
  const lines=stats.map((s,i)=>JSON.stringify(names[i])+': пустых '+s.empty+
    (s.numeric&&s.empty<count?', мин. '+s.min+', макс. '+s.max:''));
  const summary=['Сводка CSV. Исходные строки не приложены.',
    'Строк данных: '+count+'. Столбцов: '+names.length+'.',...lines].join('\n');
  return {count,select(range=''){
    let data=summary,suffix='summary.txt';
    if(range.startsWith('=')){
      const value=range.slice(1),rows=records(text);
      if(!value)throw new Error('Введите значение после =');
      rows.next();
      data=text.slice(0,ends[0]);
      let i=0;
      for(const row of rows){
        if(row.includes(value))data+=text.slice(ends[i],ends[i+1]);
        if(data.length>limit)break;
        i++;
      }
      if(data.length===ends[0])throw new Error('Нет совпадений.');
      suffix='matches.csv';
    }else if(range){
      const m=/^([1-9]\d*)(?:-([1-9]\d*))?$/.exec(range);
      const a=Number(m?.[1]),b=Number(m?.[2]??a);
      if(!(a<=b&&b<=count))throw new Error('Укажите номер или диапазон от 1 до '+count+'.');
      data=text.slice(0,ends[0])+text.slice(ends[a-1],ends[b]);
      suffix='rows-'+range+'.csv';
    }
    if(new TextEncoder().encode(data).length>limit)throw new Error('Больше 8 КиБ. Выберите меньше строк.');
    return {text:data,suffix};
  }};
}

export const summarize=text=>table(text).select().text;

if(typeof window!=='undefined')window.csv=table;
