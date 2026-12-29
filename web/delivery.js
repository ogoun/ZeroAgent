// Only an explicit retry of the same clarification in this tab reuses its
// receipt. Do not retain the text in browser storage, or replay approvals.
const pending=new Map();
window.delivery=async(act,room,id,kind,text)=>{
  const bytes=new TextEncoder().encode(JSON.stringify([room,id,kind,text]));
  const key=String(new Uint8Array(await crypto.subtle.digest('SHA-256',bytes)));
  const ticket=pending.get(key) || crypto.randomUUID();
  pending.set(key,ticket);
  try{
    await act(id,kind,text,undefined,undefined,false,ticket);
    pending.delete(key);
  }catch(error){
    if(error instanceof TypeError){
      throw Error('Подтверждение доставки не получено. Текст остался в этой вкладке. Повторите отправку без изменений, чтобы сверить доставку.');
    }
    throw error;
  }
};
