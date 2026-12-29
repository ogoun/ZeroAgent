import {test,expect} from '@playwright/test';
import {withLocalModel} from './test-model.js';

// Observe complete SSE frames delivered to the real client. A second authenticated
// GET at the end of the run gives an independent uninterrupted view of the session.
async function observe(page) {
  await page.addInitScript(()=>{
    const request=window.fetch.bind(window);
    const trace=window.streamTrace={starts:[],events:[]};
    function record(events) {
      const decoder=new TextDecoder();
      let pending='';
      return chunk=>{
        pending+=decoder.decode(chunk,{stream:true});
        const frames=pending.split('\n\n');
        pending=frames.pop();
        for(const frame of frames){
          const line=frame.split('\n').find(row=>row.startsWith('data:'));
          if(!line)continue;
          const {id,kind,text}=JSON.parse(line.slice(5));
          events.push({id,kind,text:kind==='delta'?text:''});
        }
      };
    }
    window.fetch=async(url,init)=>{
      const result=await request(url,init);
      if(new URL(url,document.baseURI).pathname!=='/api/events'||!result.ok)return result;
      const cursor=Number(new Headers(init.headers).get('Last-Event-ID'));
      trace.starts.push({cursor,previous:trace.events.at(-1)?.id??0});
      const capture=record(trace.events);
      return new Response(result.body.pipeThrough(new TransformStream({
        transform(chunk,controller){capture(chunk);controller.enqueue(chunk);}
      })),{headers:result.headers});
    };
    window.streamReference=async()=>{
      const res=await request('/api/events',{signal:AbortSignal.timeout(5000),
        headers:{'X-ZeroAgent':sessionStorage.getItem('zeroagent'),'Last-Event-ID':'0'}});
      if(!res.ok)throw Error('replay refused');
      const reader=res.body.getReader(),events=[],capture=record(events);
      try{
        const target=trace.events.at(-1).id;
        while(!events.length||events.at(-1).id<target){
          const {done,value}=await reader.read();
          if(done)throw Error('short replay');
          capture(value);
        }
        return events;
      }finally{await reader.cancel();}
    };
  });
}

test('reconnect twice during generation and replay every SSE event once',async({page,context},info)=>{
  test.setTimeout(45000);
  await observe(page);
  let stream,calls=0;
  const piece=(delta,finish_reason=null)=>stream.write('data: '+JSON.stringify({
    model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
  let expected='Начало|Проверяем начало потока.\n';
  await withLocalModel(page,info,(_,response)=>{
    calls++;
    stream=response;
    stream.writeHead(200,{'Content-Type':'text/event-stream'});
    piece({role:'assistant',content:expected});
    const timer=setInterval(()=>response.write(': tick\n\n'),100);
    response.on('close',()=>clearInterval(timer));
  },async({ready})=>{
    await page.setViewportSize({width:390,height:844});
    const text=page.locator('article.delta>div');
    await page.getByLabel('Задача',{exact:true}).fill('Покажи последовательность');
    await page.getByLabel('Отправить',{exact:true}).click();
    // The model decoder may hold a possible stop sequence until the next chunk.
    await expect(text).toContainText('Начало|');
    for(let part=0;part<2;part++){
      await context.setOffline(true);
      try{
        await expect(page.locator('.badge')).toHaveText('Восстановление связи');
        await expect(page.getByRole('button',{name:'Пауза',exact:true})).toBeDisabled();
        for(let i=0;i<64;i++){
          const content='строка с номером '+part+'-'+i+'🙂\n';
          expected+=content;
          piece({content});
        }
      }finally{await context.setOffline(false);}
      await expect(text).toContainText('строка с номером '+part+'-60🙂',{timeout:10000});
      const current=await text.textContent();
      expect(current).toBe(expected.slice(0,current.length));
    }
    piece({content:'Конец\n'});
    expected+='Конец\n';
    piece({},'stop');
    stream.end('data: [DONE]\n\n');
    await ready();
    expect(calls).toBe(1);
    // Ready acknowledges the model. The last Markdown render is asynchronous.
    // Compare every character (including trailing spaces and newlines).
    await expect.poll(()=>text.textContent(),{timeout:2000}).toBe(expected);
    const {events,starts,reference}=await page.evaluate(async()=>({
      ...window.streamTrace,reference:await window.streamReference()
    }));
    expect(starts).toHaveLength(3);
    for(const {cursor,previous} of starts)expect(cursor).toBe(previous);
    expect(starts[1].cursor).toBeGreaterThan(0);
    expect(starts[2].cursor).toBeGreaterThan(starts[1].cursor);
    expect(reference.map(e=>e.id)).toEqual(reference.map((_,i)=>i+1));
    expect(reference.some(e=>e.kind==='gap')).toBe(false);
    expect(events).toEqual(reference);
    expect(events.filter(e=>e.kind==='delta').map(e=>e.text).join('')).toBe(expected);
    await expect(page.locator('article.accepted',{hasText:'Покажи последовательность'})).toHaveCount(1);
    expect(await page.evaluate(()=>document.documentElement.scrollWidth)).toBe(390);
    console.log('SSE replay',JSON.stringify({events:events.length,cursors:starts.map(s=>s.cursor)}));
  });
});
