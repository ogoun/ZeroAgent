<script>
  import {activeTree,act} from './session.js';
  let {id,disabled=false}=$props();
  let tree=$state(null),error=$state('');
  const pending=$state({}),errors=$state({});
  const receipts={pending_safe_point:'Запрос сохранён',applied:'Команда выполнена',rejected:'Команда отклонена'};
  const actions={pause:'Пауза',resume:'Продолжение',cancel:'Отмена',correct:'Уточнение'};
  const notes=$state({});
  function facts({context,last,quiet_ms,usage:u,priced,gpu_measured,id,parent,revision}){
    return [
      revision,
      context && 'Оценка входа последнего запроса · '+context.estimate+' из '+context.window+' токенов',
      last && 'Последнее событие · '+last.kind+(last.detail?' · '+last.detail:''),
      quiet_ms!=null && 'Без новых событий · '+Math.floor(quiet_ms/1000)+' с',
      u.metered?'Замеров '+u.metered+' из '+u.calls+' · вход '+u.input+' · из кэша '+u.cached+' · выход '+u.output:'Расход токенов ещё не измерен',
      priced && 'Стоимость · '+u.cost_usd+' USD за '+priced+' из '+u.calls+' запросов',
      gpu_measured && 'Время GPU · '+u.gpu_ms+' мс за '+gpu_measured+' из '+u.calls+' запросов',
      'Запуск '+id,
      parent && 'Родитель '+parent
    ].filter(Boolean);
  }
  const bytes=text=>new TextEncoder().encode(text?.trim()||'').length;
  async function controlWorker({id:worker,generation},action,now=false){
    if(disabled || pending[worker]===generation)return;
    pending[worker]=generation;
    errors[worker]='';
    try{
      const correct=action==='correct';
      await act(id,action+'_worker'+(now?'_now':''),correct?notes[worker].trim():'',undefined,{id:worker,generation});
      if(correct){
        notes[worker]='';
        delete pending[worker];
      }
    }catch(e){
      delete pending[worker];
      errors[worker]=e.message;
    }
  }
  const roles={top:'Основной агент',orchestrator:'Координатор',worker:'Исполнитель'};
  const states={queued:'В очереди',running:'В работе',pausing:'Остановка',paused:'Пауза',
    cancelling:'Идёт отмена',blocked_on_budget:'Исчерпан бюджет',done:'Готово',
    partial:'Частично',blocked:'Заблокирован',failed:'Ошибка',cancelled:'Отменено'};
  const stamp=ts=>new Date(ts).toLocaleTimeString('ru-RU');
  $effect(()=>{
    const controller=new AbortController();
    let timer;
    async function refresh(){
      try{
        tree=await activeTree(id,controller.signal);
        error='';
      }catch(e){error=e.message;}
      if(!controller.signal.aborted)timer=setTimeout(refresh,2000);
    }
    refresh();
    return ()=>{clearTimeout(timer);controller.abort();};
  });
</script>

<section class="agent-tree" aria-label="Дерево агентов">
  <link rel="stylesheet" href="/tree.css"/>
  {#if error}<p class="waiting">{error}</p>
  {:else if !tree}<p>Получаем состояние агентов…</p>{/if}
  {#if tree}
    {#if tree.helper}
      {@const h=tree.helper}
      {@const busyLocal=h.enabled && tree.agents.some(a=>a.tool==='local_analyze'||(a.role==='worker'&&a.model&&a.model===h.model&&a.status==='running'))}
      <section class="local-helper" aria-label="Локальный помощник">
        <strong>Локальный помощник</strong> · {h.profile}{h.model&&h.model!==h.profile?' · '+h.model:''}
        · {h.enabled?(busyLocal?'В работе':!h.usage?'Состояние неизвестно':h.usage.calls?'Готов к следующему запросу':'Готов · пока без запросов'):'Не участвует в этой задаче'}
        {#if h.usage}
          <p>Запросов {h.usage.calls} · вход {h.usage.input} · выход {h.usage.output}{h.usage.missing?' · без замера '+h.usage.missing:''}</p>
          {#if h.usage.calls}<p>Расход помощника уже включён в показатели запусков.</p>{/if}
        {:else}<p>Расход токенов ещё не измерен</p>{/if}
      </section>
    {/if}
    {#each tree.agents as row, index (row.id)}
      <details class:child={row.parent!=null}>
        <summary>
          <strong>{roles[row.role]}{index?' '+index:''}</strong> · {states[row.status]}
          {row.model?' · '+row.model:''}{row.tool?' · выполняется '+row.tool:''}{row.plan?' · шагов '+row.plan.completed+'/'+row.plan.total:''}
          {#if row.context}
            {@const ctx=row.context}
            <span class="meter" title="Оценка входа последнего запроса"> · контекст ≈ {Math.round(100*ctx.estimate/ctx.window)} %</span>
          {/if}
          {#if row.last}<time datetime={row.last.ts}>{stamp(row.last.ts)}</time>{/if}
        </summary>
        {#each facts(row) as line}<p>{line}</p>{/each}
        {#each row.stops || [] as stop}
          <p>{actions[stop.action]} · {receipts[stop.status]} · команда {stop.command}</p>
        {/each}
        {#if row.role==='worker' && row.parent===tree.root && ['running','paused'].includes(row.status)}
          {@const paused=row.status==='paused'}
          {@const busy=disabled || pending[row.id]===row.generation || row.stops?.some(s=>s.status==='pending_safe_point' && s.action!=='correct')}
          <div class="controls">
            <button disabled={busy} onclick={()=>controlWorker(row,paused?'resume':'pause')}>
              {paused?'Продолжить работу исполнителя':'Приостановить исполнителя'} {index}
            </button>
            <button disabled={busy} onclick={()=>controlWorker(row,'cancel')}>Отменить исполнителя {index}</button>
          </div>
          {#if row.can_correct}
            {@const size=bytes(notes[row.id])}
            {@const waiting=row.stops?.some(s=>s.action==='correct' && s.status==='pending_safe_point')}
            {@const locked=busy || waiting || !size || size>2048}
            <label>Уточнение для исполнителя {index}
              <textarea rows="2" bind:value={notes[row.id]} disabled={busy}></textarea>
            </label>
            {#if size>2048}<p role="alert">Сократите текст до 2048 байт. Сейчас {size}.</p>
            {:else if waiting}<p>{paused?'Уточнение сохранено. Продолжите работу исполнителя.':'Исполнитель ещё не применил уточнение.'}</p>{/if}
            <div class="controls">
              <button disabled={locked} onclick={()=>controlWorker(row,'correct')}>{paused?'Передать при продолжении':'Передать на следующем шаге'}</button>
              {#if !paused}<button disabled={locked} onclick={()=>controlWorker(row,'correct',true)}>Прервать ответ и уточнить</button>{/if}
            </div>
          {/if}
          {#if errors[row.id]}<p role="alert">{errors[row.id]}</p>{/if}
        {/if}
      </details>
    {/each}
    {#if tree.more}<p>Показаны первые {tree.agents.length} агентов. Все доступны через bfg progress.</p>{/if}
  {/if}
</section>

