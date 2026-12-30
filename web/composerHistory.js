// Rebuild from accepted events on reconnect. No extra copy in browser storage.
export function composerHistory(){
  const chats=new Map();
  let entries, cursor;
  function select(project,general){
    // A replay gap may hide a project switch. Wait for the next state event.
    if(project===undefined){entries=null;return;}
    const key=(general?'g':'p')+project;
    if(!chats.has(key))chats.set(key,[]);
    const next=chats.get(key);
    if(next!==entries)cursor=null;
    entries=next;
  }
  function record(text){
    if(!entries || !text || entries.at(-1)===text)return;
    entries.push(text);
  }
  function navigate(e){
    const up=e.key==='ArrowUp';
    if(!entries?.length || (!up && e.key!=='ArrowDown') || e.isComposing || e.defaultPrevented ||
      e.shiftKey || e.ctrlKey || e.metaKey || e.altKey)return;
    const {value,selectionStart:start,selectionEnd:end}=e.currentTarget;
    // Let the browser move the caret in new or edited drafts and inside a recalled prompt.
    if(start!==end || (start && start!==value.length) || (value && value!==entries[cursor]))return;
    if(!up && !value)return;
    e.preventDefault();
    cursor=Math.max(0,(value?cursor:entries.length)+(up?-1:1));
    return entries[cursor]??'';
  }
  const clear=(key,general)=>{chats.delete((general?'g':'p')+key);entries=cursor=null};
  return {select,record,navigate,clear,reset:()=>{cursor=null}};
}
