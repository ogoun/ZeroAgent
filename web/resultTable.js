// Read cell values only. Never evaluate formulas or follow workbook links.
const MAX_ROWS=10001, MAX_COLS=64, MAX_CELLS=160000;
function delimited(text,delimiter){
  const out=[];
  let row=[],value='',quoted=false,cells=0,limited=false;
  for(let i=0;i<=text.length;i++){
    const c=text[i];
    if(c==='"'&&(quoted||!value)){
      if(quoted&&text[i+1]==='"'){value+='"';i++}
      else quoted=!quoted;
    }else if(c===undefined||(!quoted&&(c===delimiter||c==='\n'||c==='\r'))){
      if(row.length<MAX_COLS)row.push(value);else limited=true;
      value='';
      if(c===delimiter)continue;
      if(c==='\r'&&text[i+1]==='\n')i++;
      if(row.length>1||row[0])out.push(row);
      cells+=row.length;
      row=[];
      if(out.length>=MAX_ROWS||cells>=MAX_CELLS){limited=i+1<text.length||limited;break}
    }else value+=c;
  }
  return {out,limited};
}
function objects(text,lines){
  let items=lines?text.trim().split(/\r?\n/,MAX_ROWS).map(s=>JSON.parse(s)):JSON.parse(text);
  if(!Array.isArray(items))items=[items];
  const rows=items.slice(0,MAX_ROWS-1).map(o=>o&&typeof o==='object'?o:{value:o});
  const names=new Set();
  let limited=items.length>rows.length;
  for(const row of rows)for(const key of Object.keys(row)){
    if(names.size<MAX_COLS)names.add(key);else if(!names.has(key))limited=true;
  }
  const header=[...names];
  const n=Math.floor(MAX_CELLS/Math.max(1,header.length));
  return {out:[header,...rows.slice(0,n).map(row=>header.map(k=>{
    const v=Object.hasOwn(row,k)?row[k]:null;
    return v==null?'':typeof v==='string'?v:JSON.stringify(v);
  }))],limited:limited||n<rows.length};
}
async function workbook(blob){
  const buf=await blob.arrayBuffer(),d=new DataView(buf);
  const u16=i=>d.getUint16(i,true),u32=i=>d.getUint32(i,true);
  let p=buf.byteLength-22;
  while(p>=0&&p>=buf.byteLength-65557&&u32(p)!==0x06054b50)p--;
  if(p<0||u32(p)!==0x06054b50||u16(p+10)>4096)throw Error();
  const files=new Map(),decode=b=>new TextDecoder().decode(b);
  let offset=u32(p+16);
  for(let i=0;i<u16(p+10);i++){
    if(u32(offset)!==0x02014b50)throw Error();
    const n=u16(offset+28);
    const name=decode(new Uint8Array(buf,offset+46,n));
    files.set(name,offset);
    offset+=46+n+u16(offset+30)+u16(offset+32);
  }
  async function xml(name){
    const c=files.get(name);
    if(c==null)return null;
    const pos=u32(c+42),method=u16(c+10),size=u32(c+24);
    if(u32(pos)!==0x04034b50||size>12*1024*1024||![0,8].includes(method))throw Error();
    const start=pos+30+u16(pos+26)+u16(pos+28);
    let stream=blob.slice(start,start+u32(c+20)).stream();
    if(method)stream=stream.pipeThrough(new DecompressionStream('deflate-raw'));
    const bytes=new Uint8Array(size);
    let index=0;
    for await(const part of stream){bytes.set(part,index);index+=part.length}
    const source=decode(bytes);
    if(index!==size||/<!DOCTYPE/i.test(source))throw Error();
    const doc=new DOMParser().parseFromString(source,'application/xml');
    if(doc.querySelector('parsererror'))throw Error();
    return doc;
  }
  const book=await xml('xl/workbook.xml'),rels=await xml('xl/_rels/workbook.xml.rels');
  const sheets=[];
  for(const entry of book.querySelectorAll('sheet')){
    const target=[...rels.querySelectorAll('Relationship')].find(r=>r.getAttribute('Id')===entry.getAttribute('r:id'))?.getAttribute('Target');
    const path=target?.startsWith('/')?target.slice(1):'xl/'+target;
    if(/^xl\/worksheets\/[\w.-]+\.xml$/.test(path)&&files.has(path))sheets.push([entry.getAttribute('name'),path]);
  }
  const shared=await xml('xl/sharedStrings.xml');
  const strings=shared?[...shared.querySelectorAll('si')].map(n=>n.textContent):[];
  return {sheets,async sheet(i){
    const doc=await xml(sheets[i][1]);
    let limited=false,used=0;
    const out=[];
    for(const node of doc.querySelectorAll('sheetData > row')){
      const row=[];
      for(const cell of node.children){
        const address=cell.getAttribute('r')?.match(/^[A-Z]+/);
        let x=address?[...address[0]].reduce((n,c)=>26*n+c.charCodeAt(0)-64,0)-1:row.length;
        if(x>=MAX_COLS){limited=true;continue}
        const val=cell.querySelector('v')?.textContent??'';
        const type=cell.getAttribute('t');
        row[x]=type==='s'?strings[Number(val)]??'':type==='inlineStr'?cell.querySelector('is')?.textContent??'':val;
      }
      if(row.length)out.push(row);
      used+=row.length;
      if(out.length>=MAX_ROWS||used>=MAX_CELLS){limited=true;break}
    }
    return {out,limited};
  }};
}
function numeric(value){
  if(!value?.trim())return NaN;
  return Number(value.replace(',','.'));
}
function plot({el,button,controls},root,header,rows,axes){
  const bar=el(root,'div','','za-bar');
  function select(name,n){
    const control=el(el(bar,'label',name),'select');
    for(const k of axes)control.add(new Option(header[k],k));
    control.selectedIndex=n;control.onchange=reset;return control;
  }
  const x=select('X',0),y=select('Y',1);
  let factor=1,selected=null,points=[];
  controls(bar,()=>zoom(2),()=>zoom(.5),reset);
  const canvas=el(root,'canvas','','za-plot');
  canvas.width=960;canvas.height=540;
  const note=el(root,'output','Выберите точку на графике');
  function reset(){factor=1;selected=null;draw()}
  function zoom(k){factor=Math.max(1,Math.min(64,factor*k));draw()}
  function draw(){
    const a=+x.value,b=+y.value;
    const pairs=rows.map(row=>[numeric(row[a]),numeric(row[b]),row]).filter(([u,v])=>Number.isFinite(u)&&Number.isFinite(v));
    const g=canvas.getContext('2d');
    g.clearRect(0,0,960,540);g.font='18px system-ui';g.fillStyle=getComputedStyle(root).color;
    note.textContent=selected?describe(selected):'Выберите точку на графике';
    if(!pairs.length){points=[];return}
    const scale=(index,col,start,length)=>{
      const values=pairs.map(p=>p[index]);
      const low=Math.min(...values),high=Math.max(...values);
      const span=((high-low)||1)*1.1/factor;
      const from=(factor>1&&selected?numeric(selected[col]):(low+high)/2)-span/2;
      for(let i=0;i<=4;i++){
        const pos=start+length*i/4;
        g.fillText(String(+(from+span*i/4).toPrecision(4)),index?4:pos-20,index?pos:530,82);
      }
      return value=>start+(value-from)*length/span;
    };
    const sx=scale(0,a,90,810),sy=scale(1,b,490,-460);
    g.strokeStyle=g.fillStyle;g.strokeRect(90,30,810,460);
    points=pairs.map(([u,v,row])=>[sx(u),sy(v),row]).filter(([u,v])=>u>=90&&u<=900&&v>=30&&v<=490);
    for(const [u,v,row] of points){
      g.beginPath();g.fillStyle=row===selected?'#ea580c':'#0891b2ce';
      g.arc(u,v,row===selected?8:4,0,Math.PI*2);g.fill();
    }
  }
  function describe(row){return header.map((k,i)=>k+' = '+(row[i]??'').slice(0,200)).join(' · ')}
  function nearest(event){
    const scale=canvas.width/canvas.clientWidth;
    const u=event.offsetX*scale,v=event.offsetY*scale;
    let dist=16*scale,found=null;
    for(const [x,y,row] of points){
      const d=Math.hypot(u-x,v-y);
      if(d<dist){dist=d;found=row}
    }
    return found;
  }
  canvas.onpointermove=e=>{const row=nearest(e)||selected;note.textContent=row?describe(row):'Выберите точку на графике'};
  canvas.onclick=e=>{selected=nearest(e);draw()};
  draw();
}
export async function table(ctx){
  const {root,bar,blob,ext,el,button,signal}=ctx;
  let seq=0;
  if(ext==='xlsx'){
    const wb=await workbook(blob);
    const pick=el(bar,'select');
    pick.ariaLabel='Лист';
    for(const [name] of wb.sheets)pick.add(new Option(name));
    pick.onchange=async()=>{
      const current=++seq;
      const result=await wb.sheet(pick.selectedIndex);
      if(current===seq&&!signal.aborted)render(result);
    };
    await pick.onchange();
  }else{
    const text=await blob.text();
    const delimiter=ext==='tsv'?'\t':/^[^,\r\n]*;/.test(text)?';':',';
    render(ext.startsWith('json')?objects(text,ext==='jsonl'):delimited(text,delimiter));
  }
  function render({out,limited}){
    root.replaceChildren();
    if(!out.length)return;
    const names=out.shift();
    const header=Array.from({length:out.reduce((m,r)=>Math.max(m,r.length),names.length)},(_,i)=>names[i]||'#'+(i+1));
    if(limited)el(root,'small','Показана часть данных. Для полного набора скачайте файл.');
    const axes=header.map((_,k)=>k).filter(k=>out.some(r=>Number.isFinite(numeric(r[k]))));
    const actions=el(root,'div','','za-bar');
    const main=el(root,'div');
    if(axes.length>1){
      button(actions,'Таблица',()=>draw());
      button(actions,'График',()=>{main.replaceChildren();plot(ctx,main,header,rows,axes)});
    }
    let rows=out,start=0,col=-1,sign=1;
    const find=el(actions,'input');
    find.type='search';find.placeholder='Фильтр по строкам';find.ariaLabel=find.placeholder;
    find.oninput=()=>{
      const key=find.value.toLowerCase();
      rows=out.filter(r=>r.some(v=>v.toLowerCase().includes(key)));
      start=0;draw();
    };
    const size=25;
    function draw(){
      main.replaceChildren();
      const page=el(main,'div','','za-bar');
      button(page,'‹',()=>{start-=size;draw()}).disabled=!start;
      el(page,'span',(rows.length?start+1:0)+'–'+Math.min(start+size,rows.length)+' / '+rows.length);
      button(page,'›',()=>{start+=size;draw()}).disabled=start+size>=rows.length;
      const grid=el(el(main,'div','','za-grid'),'table');
      const head=el(el(grid,'thead'),'tr');
      for(const [k,name] of header.entries())button(el(head,'th'),name+(col===k?(sign===1?' ↑':' ↓'):''),()=>{
        sign=k===col?-sign:1;col=k;start=0;
        const compare=new Intl.Collator(undefined,{numeric:true});
        rows=[...rows].sort((a,b)=>sign*((numeric(a[k])-numeric(b[k]))||compare.compare(a[k]??'',b[k]??'')));draw();
      });
      const body=el(grid,'tbody');
      for(const r of rows.slice(start,start+size)){
        const line=el(body,'tr');
        for(let i=0;i<header.length;i++)el(line,'td',(r[i]??'').slice(0,4000));
      }
    }
    draw();
  }
}
