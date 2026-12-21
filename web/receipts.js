function settle(feed,row,card,status,ok,failed){
  if(row && !row.pending)return;
  const result={pending:false,unknown:false,rejected:status==='rejected',
    state:status==='applied'?ok:failed};
  if(row)Object.assign(row,result);
  else feed.push({...card,...result});
}

// A correction can outlive the SSE log and finish during a new /resume.
// Only the durable run and command identify the original request.
export function confirmCorrection(feed,run,id,{source,command,status}){
  if(!source || !command || !['applied','rejected'].includes(status))return;
  const row=feed.findLast(x=>x.kind==='accepted' && x.source===source && x.command===command);
  settle(feed,row,{id,run,kind:'accepted',source,command},status,'Поправка применена','Поправка отклонена');
}

function sameRequest(a,b){
  return a?.command===b.command && a.action===b.action &&
    a.generation===b.generation && a.worker===b.worker;
}

export function stopEvent(feed,run,current,id,kind,request){
  if(!request.command)return current;
  const row=feed.findLast(x=>x.run===run && sameRequest(x.stop,request));
  const card={id,kind:'stop',stop:request,run};
  if(kind==='stopping'){
    if(row)return current;
    feed.push({...card,pending:true,state:'Запрос сохранён, ожидается подтверждение'});
    return request.worker?current:request;
  }
  if(!['applied','rejected'].includes(request.status))return current;
  settle(feed,row,card,request.status,'Команда выполнена','Команда отклонена');
  // A cancellation may already have superseded the rejected pause.
  return row?.rejected && sameRequest(current,request)?null:current;
}

export function finishRequests(feed,run){
  for(const row of feed){
    if(row.run!==run)continue;
    if(row.pending){
      row.state='Нет подтверждения. Проверьте ход задачи.';
      row.unknown=true;
    }
    if(row.tool && !row.result)row.unknown=true;
  }
}
