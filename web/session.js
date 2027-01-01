// Секрет из фрагмента не отправляется браузером с HTTP-запросом.
const link = location.hash.slice(1);
if (location.hash) history.replaceState(null, '', '/');

// A new process on the same port must always start with its own invitation.
export const instance = document.documentElement.dataset.bfg;
export const remote=document.documentElement.dataset.relay;
let proof=remote||'';
export const hasLink = !instance && /^[\da-f]{64}$/.test(link);
export const paired = !!instance && !hasLink;
// Reloading to switch languages must keep an unused invitation in the fragment.
// Never persist the pairing link in web storage or send it in an HTTP URL.
window.addEventListener('zero-before-language-reload', () => {
  if (hasLink && !proof) history.replaceState(null, '', '/#' + link);
});

export async function pair(code,load) {
  proof = await (await load('access'))({pair:link + '.' + code});
}

let current='',generation=0,stream;
const key=()=> 'bfg.project.'+(remote?location.pathname:sessionStorage.getItem('zeroagent.instance')||instance||location.pathname);
try{if(paired)current=sessionStorage.getItem(key())?.match(/^[a-f0-9]{64}$/)?.[0]||''}catch{}
export const room=()=>current;
export function selectRoom(id){
  generation++;
  stream?.abort();
  current=id;
  try{sessionStorage.setItem(key(),id)}catch{}
}
const path=view=>'./api/'+(current&&!['rooms','relay','terminals','upgrade','daemon'].includes(view)?'project/'+current+'/':'')+view;
async function post(view,body,signal){
  // Loading a view before the tab has joined must not spend a login attempt.
  if(!proof)throw Error();
  const origin=generation;
  const headers={'X-ZeroAgent':proof,'X-ZeroAgent-Lang':document.documentElement.lang};
  if(current&&view==='upgrade')headers['X-ZeroAgent-Project']=current;
  const result=await fetch(path(view),{method:'POST',headers,body:JSON.stringify(body),signal});
  if(origin!==generation)throw Error();
  return result;
}
export async function act(id,kind,text='',attachment,worker,composer,delivery) {
  const result = await post('act',{id,kind,text,attachment,worker,composer,delivery});
  if (!result.ok) throw Error(result.status === 409
    ? 'Запрос уже закрыт. Проверьте текущий шаг.'
    : 'Действие не принято. Проверьте соединение и длину сообщения.');
}

export async function activeTree(id,signal,view='tree') {
  const result=await post(view,id,signal);
  if(!result.ok)throw Error('Нет свежих данных. Повторяем запрос…');
  if(view==='workspace' && /^(image\/|video\/|application\/octet-stream$)/.test(result.headers.get('Content-Type')))return result.blob();
  return result.json();
}

export async function listen(receive,status,nodes,load,relay) {
  const origin=generation;
  let after = 0;
  let delay = 400;
  while(origin===generation) {
    const controller = stream = new AbortController();
    const abort = () => controller.abort();
    window.addEventListener('offline',abort);
    window.addEventListener('pagehide',abort);
    let timer=setTimeout(abort,35000);
    try {
      if (!proof) {
        proof = await (await load('access'))({instance,signal:controller.signal,status});
        if (!proof) return;
      }
      if(origin!==generation)return;
      const result = await fetch(path('events'), {
        signal:controller.signal,
        headers:{'X-ZeroAgent':proof,'X-ZeroAgent-Lang':document.documentElement.lang,'Last-Event-ID':String(after)}
      });
      if(origin!==generation)return;
      if(current && result.status===404){receive({kind:'closedRoom'});return}
      if (result.status === 401 || result.status === 429) {
        if(remote && result.status===401){location.reload();return}
        sessionStorage.removeItem('zeroagent');
        status('denied');
        return;
      }
      if (!result.ok) throw Error();
      const reader = result.body.pipeThrough(new TextDecoderStream()).getReader();
      let pending = '';
      status('online');
      if(result.headers.has('x-operators'))nodes();
      if(!remote && result.headers.has('x-relay'))relay();
      delay = 400;
      for (;;) {
        const {done,value} = await reader.read();
        if (done) break;
        clearTimeout(timer);
        timer=setTimeout(abort,35000);
        pending += value;
        const frames = pending.split('\n\n');
        pending = frames.pop();
        for (const frame of frames) {
          const line = frame.split('\n').find(row=>row.startsWith('data:'));
          if (!line) continue;
          const item = JSON.parse(line.slice(5));
          if(origin!==generation)return;
          if (item.id <= after) continue;
          if (item.id !== after + 1 && item.kind !== 'gap') throw Error();
          if(current&&item.kind==='exit'){receive({kind:'closedRoom'});return}
          receive(item);
          after = item.id;
          if (item.kind === 'exit') {
            reader.cancel().catch(()=>{});
            try {sessionStorage.removeItem('zeroagent');localStorage.removeItem('zeroagent.reopen');} catch {}
            return;
          }
        }
      }
    } catch { /* Повторяем только чтение с последнего обработанного номера. */ }
    finally {clearTimeout(timer);window.removeEventListener('offline',abort);window.removeEventListener('pagehide',abort);abort();}
    if(origin!==generation)return;
    status('offline');
    await new Promise(resolve=>setTimeout(resolve,delay));
    delay = Math.min(5000, delay*2);
  }
}
