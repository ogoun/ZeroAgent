import {test,expect} from '@playwright/test';
import {withLocalModel} from './test-model.js';
import {media} from './test-media.js';
import {readFileSync,writeFileSync,unlinkSync} from 'node:fs';
import {join} from 'node:path';
import {deflateRawSync,crc32} from 'node:zlib';

// Two tiny worksheets, sparse columns, cached values and shared text.
function workbook(){
  const files={
    'xl/workbook.xml':'<workbook xmlns:r="urn:rels"><sheets><sheet name="One" r:id="r1"/><sheet name="Two" r:id="r2"/></sheets></workbook>',
    'xl/_rels/workbook.xml.rels':'<Relationships><Relationship Id="r1" Target="worksheets/sheet1.xml"/><Relationship Id="r2" Target="/xl/worksheets/sheet2.xml"/></Relationships>',
    'xl/sharedStrings.xml':'<sst><si><t>Latitude</t></si></sst>',
    'xl/worksheets/sheet1.xml':'<worksheet><sheetData><row><c r="A1" t="s"><v>0</v></c><c r="C1" t="inlineStr"><is><t>Longitude</t></is></c></row><row><c r="C2"><f>2+3</f><v>5</v></c></row></sheetData></worksheet>',
    'xl/worksheets/sheet2.xml':'<worksheet><sheetData><row><c r="A1" t="inlineStr"><is><t>Month</t></is></c></row><row><c r="A2"><v>9</v></c></row></sheetData></worksheet>'
  };
  const items=[],index=[];
  let offset=0;
  for(const [name,value] of Object.entries(files)){
    const bytes=Buffer.from(value),data=deflateRawSync(bytes),entry=Buffer.alloc(30),record=Buffer.alloc(46);
    entry.writeUInt32LE(0x04034b50);entry.writeUInt16LE(20,4);entry.writeUInt16LE(8,8);
    entry.writeUInt32LE(crc32(bytes),14);entry.writeUInt32LE(data.length,18);
    entry.writeUInt32LE(bytes.length,22);entry.writeUInt16LE(name.length,26);
    record.writeUInt32LE(0x02014b50);entry.copy(record,6,4);record.writeUInt32LE(offset,42);
    offset+=entry.length+name.length+data.length;
    items.push(entry,Buffer.from(name),data);index.push(record,Buffer.from(name));
  }
  const end=Buffer.alloc(22);
  end.writeUInt32LE(0x06054b50);end.writeUInt16LE(index.length/2,8);end.writeUInt16LE(index.length/2,10);
  end.writeUInt32LE(Buffer.concat(index).length,12);end.writeUInt32LE(offset,16);
  return Buffer.concat([...items,...index,end]);
}
function wav(){
  const data=Buffer.alloc(8044,128);
  data.write('RIFF');data.writeUInt32LE(8036,4);data.write('WAVEfmt ',8);
  data.writeUInt32LE(16,16);data.writeUInt16LE(1,20);data.writeUInt16LE(1,22);
  data.writeUInt32LE(8000,24);data.writeUInt32LE(8000,28);data.writeUInt16LE(1,32);
  data.writeUInt16LE(8,34);data.write('data',36);data.writeUInt32LE(8000,40);
  return data;
}
async function conversation(page,info,run){
  let seq=0,job;
  await withLocalModel(page,info,(_,res,tools)=>{
    expect(tools.map(t=>t.function.name)).toContain('web_media');
    return {index:0,id:'output'+seq,type:'function',function:{name:'show_artifact',arguments:JSON.stringify(job)}};
  },async({cwd,ready})=>{
    async function show(path,data){
      if(data)writeFileSync(join(cwd,path),data);
      job={path,title:'Sample '+(++seq)};
      const input=page.getByLabel('Задача',{exact:true});
      await input.fill('Show sample '+seq);await input.press('Enter');
      const card=page.locator('article.artifact').nth(seq-1);
      await expect(card).toContainText(job.title);
      await ready();
      await card.scrollIntoViewIfNeeded();
      await expect(card.locator('a[download]')).toBeVisible();
      return card;
    }
    await run(show,cwd);
  });
}
test('collect a direct public image, then display the pinned bytes without a browser request',async({page},info)=>{
  test.skip(process.env.BFG_MEDIA_EVAL!=='verify','Uses a public PNG through the real web gateway');
  test.setTimeout(80000);
  const url='https://raw.githubusercontent.com/github/explore/main/topics/python/python.png';
  const direct=[];
  page.on('request',req=>{if(req.url().includes('raw.githubusercontent.com'))direct.push(req.url())});
  let action={name:'web_media',arguments:JSON.stringify({url,title:'Input for montage',display:false})};
  await withLocalModel(page,info,()=>({index:0,id:action.name,type:'function',function:action}),async({ready})=>{
    const input=page.getByLabel('Задача',{exact:true});
    const send=async text=>{await input.fill(text);await input.press('Enter')};
    await send('Collect this public image as input without displaying it yet. '+url);
    const yes=page.getByRole('button',{name:'Да (y)',exact:true});
    await expect.poll(async()=>{
      if(await yes.isVisible())await yes.click();
      return page.locator('.feed').getByText('Ответ принят',{exact:true}).count();
    },{timeout:55000}).toBeGreaterThan(0);
    await ready();
    await expect(page.locator('article.artifact')).toHaveCount(0);
    await send('/results');
    const row=page.locator('.za-catalog .za-row button').first();
    await expect(row).toContainText('Input for montage');
    await row.click();
    const modal=page.locator('.za-modal');
    const id=await modal.locator('details code').textContent();
    await page.keyboard.press('Escape');await page.keyboard.press('Escape');
    action={name:'show_artifact',arguments:JSON.stringify({id})};
    await send('Show the image we collected');
    const img=page.locator('article.artifact img');
    await expect(img).toBeVisible();
    await expect.poll(()=>img.evaluate(i=>i.naturalWidth)).toBeGreaterThan(0);
    expect(direct).toEqual([]);
  });
});

test('result players and copy in a narrow chat, reload keeps exact bytes',async({page},info)=>{
  test.setTimeout(60000);
  await conversation(page,info,async(show,cwd)=>{
    await media(page,cwd);
    await page.setViewportSize({width:375,height:720});
    const card=await show('обложка.png');
    await expect.poll(()=>card.locator('img').evaluate(i=>i.naturalWidth)).toBe(160);
    await card.locator('img').click();
    await expect(card.locator('.za-stage')).toHaveAttribute('data-zoom','1');
    await card.getByText('В проект',{exact:true}).click();
    const modal=page.locator('dialog.za-modal');
    await modal.locator('input').fill('обложка.png');
    await modal.getByText('Сохранить копию',{exact:true}).click();
    await expect(modal).toContainText('свободное имя');
    await modal.locator('input').fill('snapshot.png');
    await modal.getByText('Сохранить копию',{exact:true}).click();
    await expect(modal).toContainText('Копия сохранена');
    expect(readFileSync(join(cwd,'snapshot.png'))).toEqual(readFileSync(join(cwd,'обложка.png')));
    await page.keyboard.press('Escape');
    unlinkSync(join(cwd,'обложка.png'));
    const video=(await show('ролик.webm')).locator('video');
    await expect.poll(()=>video.evaluate(v=>v.videoWidth)).toBe(160);
    await video.evaluate(async v=>{v.muted=true;await v.play();v.pause()});
    const audio=(await show('silence.wav',wav())).locator('audio');
    await expect.poll(()=>audio.evaluate(a=>a.duration)).toBe(1);
    await audio.evaluate(async a=>{a.muted=true;await a.play();a.pause()});
    const gif=await show('frame.gif',Buffer.from('R0lGODlhAQABAIAAAAAAAP///ywAAAAAAQABAAACAUwAOw==','base64'));
    await expect.poll(()=>gif.locator('img').evaluate(i=>i.naturalWidth)).toBe(1);
    expect(await page.evaluate(()=>document.documentElement.scrollWidth)).toBeLessThanOrEqual(375);
    await page.reload();
    await expect(card).toContainText('Sample 1');
    await card.scrollIntoViewIfNeeded();
    await expect.poll(()=>card.locator('img').evaluate(i=>i.naturalWidth)).toBe(160);
  });
});
test('closing the process keeps the exact result attached to the reopened turn',async({page},info)=>{
  test.setTimeout(50000);
  let modelPort;
  await withLocalModel(page,info,()=>({index:0,id:'show',type:'function',function:{name:'show_artifact',arguments:JSON.stringify({path:'first.txt'})}}),
    async({cwd,ready,endpointUrl})=>{
      modelPort=Number(new URL(endpointUrl).port);
      writeFileSync(join(cwd,'first.txt'),'durable output');
      const input=page.getByLabel('Задача',{exact:true});
      await input.fill('Show first.txt');await input.press('Enter');
      await expect(page.locator('.za-stage')).toContainText('durable output');
      await ready();unlinkSync(join(cwd,'first.txt'));
    });
  await withLocalModel(page,info,()=>{throw Error('Replay should not call a model')},async()=>{
    await expect(page.locator('.feed')).toContainText('Show first.txt');
    await expect(page.locator('.za-stage')).toContainText('durable output');
  },{trusted:true,modelPort});
});

test('table, scatter, workbook, PDF pages and inert documents',async({page},info)=>{
  test.setTimeout(60000);
  const external=[];
  page.on('request',r=>{if(r.url().includes('example.invalid'))external.push(r.url())});
  await conversation(page,info,async show=>{
    const csv=await show('projection.csv','x,y,group\n-3,4,"a,b"\n2,-2,z\n0,1.3,"line\nbreak"\n');
    await expect(csv.locator('tbody tr')).toHaveCount(3);
    await csv.getByText('График',{exact:true}).click();
    const plot=csv.locator('.za-plot');
    await expect(plot).toBeVisible();
    await plot.click({position:await plot.evaluate(c=>({x:c.clientWidth*.132,y:c.clientHeight*.094}))});
    await expect(csv.locator('output')).toContainText('group = a,b');
    await csv.getByText('Таблица',{exact:true}).click();
    await csv.locator('[type=search]').fill('z');
    await expect(csv.locator('tbody tr')).toHaveCount(1);
    const json=await show('data.json','[{"number":42,"other":"<b>raw</b>"}]');
    await expect(json.locator('tbody')).toContainText('<b>raw</b>');
    const book=await show('geo.xlsx',workbook());
    await expect(book.locator('thead')).toContainText('Longitude');
    await expect(book.locator('tbody')).toContainText('5');
    await book.getByLabel('Лист').selectOption({label:'Two'});
    await expect(book.locator('thead')).toContainText('Month');
    const pdf=await page.context().newPage();
    await pdf.setContent('<p>Day one</p><p style="break-before:page">Day two</p>');
    const file=await pdf.pdf();await pdf.close();
    const doc=await show('sample.pdf',file);
    await expect(doc.locator('canvas')).toBeVisible();
    await doc.getByLabel('Следующая страница').click();
    await expect(doc).toContainText('2 / 2');
    const md=await show('note.md','**Important**');
    await expect(md.locator('.za-stage strong')).toHaveText('Important');
    const html=await show('demo.html','<p>Heading</p><img src="https://example.invalid/track"><script>document.body.innerText="danger"</script>');
    await expect(html.frameLocator('iframe').locator('p')).toHaveText('Heading');
    await expect(html.frameLocator('iframe').locator('script,img')).toHaveCount(0);
    expect(external).toEqual([]);
    const other=await show('other.bin',Buffer.from([0,5,0,9]));
    await expect(other).toContainText('Предпросмотр недоступен');
  });
});
