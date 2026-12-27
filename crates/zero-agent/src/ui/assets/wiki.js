// Read-only view of the existing map. Paths and signatures are text, never HTML or links.
window.wiki=async(parent,id,request,el)=>{
  if(!parent.open||document.querySelector('.wiki'))return;
  if(!document.getElementById('wiki-css')){
    const css=el(document.head,'link');
    css.id='wiki-css';css.rel='stylesheet';css.href='./wiki.css';
  }
  const d=el(document.body,'dialog','','palette prefs wiki');
  d.setAttribute('aria-label',"Code wiki");
  d.onclose=()=>d.remove();
  d.onkeydown=e=>e.stopPropagation();
  const top=el(d,'header');
  el(top,'h2',"Code wiki");
  const close=el(top,'button','×');
  close.setAttribute('aria-label',"Close wiki");
  close.onclick=()=>d.close();
  el(d,'p',"ZeroAIMemory snapshot. Source files stay local. Loading the map does not run the model.");
  const form=el(d,'form');
  const field=(root,title)=>{
    const label=el(root,'label',title);
    const input=el(label,'input');
    input.type='search';input.autocomplete='off';input.spellcheck=false;
    return input;
  };
  const path=field(form,"Folder in solution");
  path.placeholder="Entire project";path.maxLength=1024;
  const go=el(form,'button',"Open",'primary');
  const root=el(form,'button',"Entire project");root.type='button';
  const status=el(d,'p');status.setAttribute('role','status');
  const view=el(d,'section');
  const age=s=>s==null?'':s<60?" · less than a minute ago":
    s<3600?' · '+Math.floor(s/60)+" min ago":s<86400?' · '+Math.floor(s/3600)+" h ago":' · '+Math.floor(s/86400)+" d ago";
  const load=async area=>{
    path.value=area;
    view.replaceChildren();status.textContent="Reading the code map…";
    path.disabled=go.disabled=root.disabled=true;
    try{
      const data=await request({id,action:'wiki',area:area||undefined},undefined,'memory');
      if(!d.open)return;
      if(data.error){status.textContent=data.error;return}
      const {files,edges}=data;
      status.textContent=data.name+" · files "+data.total+(data.symbols==null?'':" · symbols "+data.symbols)+age(data.age);
      if(!files.length){el(view,'p',"No mapped files are available in this folder.");return}
      const filter=field(view,"Search selection");
      filter.placeholder="File or symbol name";
      const count=el(view,'p');
      const list=el(view,'section');
      const rows=files.map((f,i)=>{
        const item=el(list,'details');
        const title=el(item,'summary',f.path);
        el(title,'small',[f.lang,f.symbols.length+" chars"].filter(Boolean).join(' · '));
        const folder=f.path.slice(0,Math.max(0,f.path.lastIndexOf('/')));
        if(folder&&folder!==area){
          el(item,'button',"Open folder "+folder).onclick=()=>load(folder);
        }
        if(!f.symbols.length)el(item,'p',"No symbols for this file in the selection.");
        for(const s of f.symbols){
          const line=el(item,'div');
          el(line,'strong',s.name);
          el(line,'small',[s.kind,s.line?"p. "+s.line:''].filter(Boolean).join(' · '));
          if(s.signature&&s.signature!==s.name)el(line,'code',s.signature);
        }
        const links=new Set();
        for(const [a,b] of edges)if(a===i||b===i)links.add(a===i?b:a);
        if(links.size){
          el(item,'h3',"Related files");
          for(const j of links)el(item,'button',files[j].path).onclick=()=>{
            filter.value='';filter.oninput();
            rows[j].open=true;
            rows[j].firstChild.focus();
            rows[j].scrollIntoView({block:'start'});
          };
        }
        return item;
      });
      filter.oninput=()=>{
        const q=filter.value.trim().toLowerCase();
        let n=0;
        files.forEach((f,i)=>{
          const matches=f.symbols.some(s=>s.name.toLowerCase().includes(q));
          rows[i].hidden=!matches&&!f.path.toLowerCase().includes(q);
          rows[i].open=!!q&&matches;
          if(!rows[i].hidden)n++;
        });
        count.textContent="Shown "+n+" of "+files.length+" files in the selection. The map includes up to 40 top-ranked files and some of their symbols.";
      };
      filter.oninput();
      rows[0].open=true;
      d.scrollTop=0;
    }catch{status.textContent="Reopen settings."}
    finally{path.disabled=go.disabled=root.disabled=false}
  };
  form.onsubmit=e=>{e.preventDefault();load(path.value.trim().replace(/\/+$/,''))};
  root.onclick=()=>load('');
  d.showModal();
  await load('');
};
