// Only an origin-bound handle AND the HttpOnly cookie can reopen the UI.
// Neither the invitation nor the API proof belongs in localStorage.
const tab = 'zeroagent', scope = 'zeroagent.instance', key = 'zeroagent.reopen';

async function accept(response) {
  const proof = await response.text();
  const saved = response.headers.get('x-zeroagent-reopen');
  try { localStorage.setItem(key,saved); } catch {}
  try {
    sessionStorage.setItem(tab,proof);
    sessionStorage.setItem(scope,saved.split('.')[0]);
  } catch { /* The active tab can still use its in-memory proof. */ }
  return proof;
}

window.access = async ({pair,instance,signal,status}) => {
  if (pair) {
    const response = await fetch('/api/pair',{method:'POST',body:pair});
    if (!response.ok) throw Error(response.status === 429
      ? 'Слишком много попыток. Подождите 30 секунд.'
      : 'Код неверный или срок действия ссылки истёк.');
    return accept(response);
  }
  try {
    const proof = sessionStorage.getItem(tab);
    if (proof && sessionStorage.getItem(scope) === instance) return proof;
  } catch {}
  let saved;
  try { saved = localStorage.getItem(key); } catch {}
  if (!saved?.startsWith(instance + '.')) {status('denied'); return '';}
  const headers = {'X-ZeroAgent-Reopen':saved.slice(instance.length + 1)};
  const reopen = () => fetch('/api/reopen',{method:'POST',headers,signal});
  let response = await reopen();
  // A just-closed tab can still be releasing its event stream.
  for(let n=0;n<6 && response.status===409;n++) {
    await new Promise(resolve=>setTimeout(resolve,300));
    response = await reopen();
  }
  if (response.status === 409) {status('occupied'); return '';}
  if (response.status === 401 || response.status === 429) {status('denied'); return '';}
  if (!response.ok) throw Error();
  return accept(response);
};
