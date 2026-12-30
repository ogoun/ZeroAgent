// The non-secret instance id changes when the local owner changes. Never use
// a login proof as a storage key. Only the composer is eligible, never replies
// to prompts, attachment contents, approvals or configuration forms.
export function draftStore(remote, instance, room) {
  const prefix='bfg.text.v1.'+(remote?location.pathname+'.'+instance:instance)+'.';
  const key=id=>prefix+(id||'main');
  const storage=()=>remote?sessionStorage:localStorage;
  const valid=s=>typeof s==='string' && s.length<=32768;
  function clear(id) {
    try { storage().removeItem(key(id)); } catch {}
  }
  return {
    enabled(){
      try { return !!instance && storage().getItem(prefix+'private')!=='1'; } catch {return false;}
    },
    toggle(enable){
      try{
        const db=storage();
        for(const k of Object.keys(db))if(k.startsWith(prefix))db.removeItem(k);
        if(!enable)db.setItem(prefix+'private','1');
      }catch{return false}
      return this.enabled();
    },
    clear,
    handoff(draft,drafts,other,buffers){
      return this.enabled()?{draft,drafts,other,room:room(),buffers:[...buffers]}:
        {room:room(),draft:'',drafts:[]};
    },
    merge(drafts,saved){
      if(!drafts.some(d=>d.room===room()))drafts.push(...saved.slice(0,20-drafts.length));
    },
    read(){
      if(!this.enabled())return;
      try{
        const row=JSON.parse(storage().getItem(key(room())));
        if(!row||!Number.isSafeInteger(row.cursor)||row.cursor<1||!valid(row.draft)||!valid(row.other)
          ||typeof row.project!=='string'||typeof row.general!=='boolean'||!Array.isArray(row.saved))return;
        row.saved=row.saved.filter(d=>d?.room===room() && typeof d.project==='string' &&
          typeof d.general==='boolean' && valid(d.text)).slice(0,20);
        return row;
      }catch{}
    },
    save(project,general,cursor,draft,other,drafts,attached){
      if(!this.enabled()||!project||!cursor)return true;
      const saved=drafts.filter(d=>d.room===room());
      if(!valid(draft)||!valid(other)){clear(room());return false}
      try{
        if(!draft&&!other&&!saved.length&&!attached)clear(room());
        else storage().setItem(key(room()),JSON.stringify({project,general,cursor,draft,other,saved,attached}));
        return true;
      }catch{clear(room());return false}
    }
  };
}
