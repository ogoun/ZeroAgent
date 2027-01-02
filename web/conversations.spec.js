import {test,expect} from '@playwright/test';
import {withLocalModel} from './test-model.js';

function respond(res,content){
  res.writeHead(200,{'Content-Type':'text/event-stream'});
  for(const [delta,finish_reason] of [[{role:'assistant',content},null],[{},'stop']])
    res.write('data: '+JSON.stringify({model:'fixture',choices:[{index:0,delta,finish_reason}]})+'\n\n');
  res.end('data: [DONE]\n\n');
}
const editor=page=>page.locator('.composer textarea');
const send=async(p,text)=>{
  await editor(p).fill(text);
  await p.getByLabel('Отправить',{exact:true}).click();
};
const ready=p=>expect(p.locator('.badge')).toHaveText('Готов к работе');
async function openList(p){
  const menu=p.locator('.toggle').first();
  if(await menu.isVisible()&&!await p.locator('aside.open').count())await menu.click();
  const button=p.locator('.threads>button');
  if((await button.getAttribute('aria-expanded'))!=='true')await button.click();
}
const pick=async(p,name)=>{
  await openList(p);
  await p.locator('.threads .catalog-row button:first-child').filter({hasText:name}).click();
  await expect(p.locator('.threads [aria-current]')).toContainText(name);
};
async function create(p,name){
  await openList(p);
  await p.locator('.threads section>button').click();
  await p.locator('.thread-form input').fill(name);
  await p.locator('.thread-form .primary').click();
  await expect(p.locator('.threads [aria-current]')).toContainText(name);
  await ready(p);
}
const post=(page,query)=>page.evaluate(async q=>{
  const r=await fetch('/api/rooms',{method:'POST',headers:{'X-ZeroAgent':sessionStorage.getItem('zeroagent')},body:JSON.stringify(q)});
  return {code:r.status,data:r.ok?await r.json():null};
},query);

test('switching general chat preserves reading position, draft and attachment across replies',async({page},info)=>{
  let n=0;
  await withLocalModel(page,info,(m,res)=>respond(res,++n===1?'project-response\n\n'.repeat(65):'general-response'),async()=>{
    await send(page,'project-message');
    await expect(page.locator('.feed')).toContainText('project-response');
    await ready(page);
    const picker=page.waitForEvent('filechooser');
    await page.getByLabel('Прикрепить файл').click();
    await (await picker).setFiles({name:'one.txt',mimeType:'text/plain',buffer:Buffer.from('data')});
    await expect(page.locator('.composer .attachment')).toHaveCount(1);
    await editor(page).fill('project-draft');
    await page.locator('.stream').evaluate(el=>{el.scrollTop=176});
    await expect(page.locator('.stream')).toHaveJSProperty('scrollTop',176);
    const toggle=page.locator('nav [data-guide="/chat"]');
    await toggle.click();
    await expect(page.locator('.path strong')).toHaveText('Общий разговор');
    await expect(page.locator('.feed')).toHaveCount(0);
    await expect(editor(page)).toHaveValue('');
    await expect(page.locator('.composer .attachment')).toHaveCount(0);
    await send(page,'general-message');
    await expect(page.locator('.feed')).toContainText('general-response');
    await expect(page.locator('.feed')).not.toContainText('project-message');
    await ready(page);
    await editor(page).fill('general-draft');
    await toggle.click();
    await expect(page.locator('.feed')).toContainText('project-response');
    await expect(page.locator('.feed')).not.toContainText('general-response');
    await expect(editor(page)).toHaveValue('project-draft');
    await expect(page.locator('.stream')).toHaveJSProperty('scrollTop',176);
    await page.getByRole('button',{name:'Убрать файл'}).click();
    await toggle.click();
    await expect(editor(page)).toHaveValue('general-draft');
    await page.reload();await ready(page);
    await expect(page.locator('.feed')).toContainText('general-response');
    await send(page,'/new');
    await expect(page.locator('.feed')).not.toContainText('general-message');
    await ready(page);
    await toggle.click();
    await expect(page.locator('.feed')).toContainText('project-message');
    await ready(page);
  });
});

test('three tabs run distinct tasks in one project and delete only an idle conversation',async({page},info)=>{
  test.setTimeout(80000);
  const pending=[], requests=[];
  await withLocalModel(page,info,(messages,res)=>{
    requests.push(JSON.stringify(messages));
    pending.push(res);
  },async()=>{
    const peers=[];
    try{
      for(const width of [1050,390]){
        const peer=await page.context().newPage();
        peers.push(peer);
        await peer.setViewportSize({width,height:800});
        await peer.goto(page.url());
        await ready(peer);
      }
      const [laptop,phone]=peers;
      await create(laptop,'Notebook');
      await create(phone,'Mobile');
      const rows=(await post(page,{op:'threads',room:''})).data.rows;
      expect(rows).toHaveLength(3);
      const old=rows.find(r=>r.name==='Notebook');
      for(const [index,p] of [page,laptop,phone].entries()){
        await send(p,'unique-task-'+index);
        await expect.poll(()=>pending.length,{timeout:10000}).toBe(index+1);
        expect(requests[index]).toContain('unique-task-'+index);
        for(let i=0;i<index;i++)expect(requests[index]).not.toContain('unique-task-'+i);
      }
      expect((await post(page,{op:'delete_thread',room:'',key:old.room,cursor:old.cursor})).code).toBe(409);
      await openList(page);
      await expect(page.locator('.threads .unlist:disabled')).toHaveCount(3);
      await pick(page,'Mobile');
      await expect(page.locator('.feed')).toContainText('unique-task-2');
      await expect(page.locator('.feed')).not.toContainText('unique-task-0');
      await expect(laptop.locator('.feed')).toContainText('unique-task-1');
      for(const [i,res] of pending.entries())respond(res,'done-for-'+i);
      pending.length=0;
      await expect(page.locator('.feed')).toContainText('done-for-2');
      await expect(phone.locator('.feed')).toContainText('done-for-2');
      await expect(laptop.locator('.feed')).toContainText('done-for-1');
      await page.reload();await ready(page);
      await expect(page.locator('.feed')).toContainText('done-for-2');
      await editor(page).fill('keep-mobile');
      await pick(page,'Основной диалог');
      await expect(page.locator('.feed')).toContainText('done-for-0');
      await expect(editor(page)).toHaveValue('');
      await editor(page).press('ArrowUp');
      await expect(editor(page)).toHaveValue('unique-task-0');
      await pick(page,'Mobile');
      await expect(editor(page)).toHaveValue('keep-mobile');
      await page.getByRole('button',{name:'Удалить диалог · Notebook'}).click();
      await page.locator('.remove-thread').click();
      await expect(page.locator('.threads')).not.toContainText('Notebook');
      await expect(laptop.locator('.feed')).toContainText('done-for-0');
      await expect(page.locator('.feed')).toContainText('done-for-2');
      expect((await post(page,{op:'open_thread',room:'',key:old.room})).code).toBe(409);
      await pick(page,'Основной диалог');await ready(page);
    }finally{
      for(const res of pending)if(!res.writableEnded)respond(res,'finish');
      for(const p of peers)await p.close();
    }
  },{slots:4});
});

test('named conversations retain separate bookmarks across full restarts',async({page},info)=>{
  test.setTimeout(80000);
  const mode=page.getByLabel('Режим работы');
  let modelPort;
  const next=(_,res)=>respond(res,'reply');
  await withLocalModel(page,info,next,async({endpointUrl})=>{
    modelPort=Number(new URL(endpointUrl).port);
    await mode.selectOption('unattended');
    await expect(mode).toHaveValue('unattended');
    await send(page,'primary-only');
    await expect(page.locator('.feed')).toContainText('reply');
    await ready(page);
    await create(page,'Notebook');
    await expect(mode).not.toHaveValue('unattended');
    await send(page,'/mode auto save');
    await page.getByRole('button',{name:'Да (y)',exact:true}).click();
    await expect(page.locator('.feed')).toContainText('Режим сохранён');
    await expect(mode).toHaveValue('auto');
    await send(page,'notebook-only');
    await expect(page.locator('.feed')).toContainText('reply');
    await ready(page);
    await pick(page,'Основной диалог');await ready(page);
    await expect(mode).toHaveValue('unattended');
  });
  await withLocalModel(page,info,next,async()=>{
    await expect(page.locator('.feed')).toContainText('primary-only');
    await expect(mode).toHaveValue('unattended');
    await expect(page.locator('.feed')).not.toContainText('notebook-only');
    await pick(page,'Notebook');await ready(page);
    await expect(mode).toHaveValue('auto');
    await expect(page.locator('.feed')).toContainText('notebook-only');
    await expect(page.locator('.feed')).not.toContainText('primary-only');
    await pick(page,'Основной диалог');await ready(page);
    await page.getByRole('button',{name:'Удалить диалог · Основной диалог'}).click();
    await page.locator('.remove-thread').click();
    await expect(page.locator('.feed')).not.toContainText('primary-only');
    await ready(page);
    await expect(mode).toHaveValue('ask');
  },{trusted:null,modelPort});
  await withLocalModel(page,info,next,async()=>{
    await expect(page.locator('main')).not.toContainText('primary-only');
    await expect(mode).toHaveValue('ask');
    await pick(page,'Notebook');await ready(page);
    await expect(mode).toHaveValue('auto');
    await expect(page.locator('.feed')).toContainText('notebook-only');
    await pick(page,'Основной диалог');await ready(page);
  },{trusted:null,modelPort});
});
