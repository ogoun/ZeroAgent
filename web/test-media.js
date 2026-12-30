import {writeFileSync} from 'node:fs';
import {resolve} from 'node:path';

export async function media(page,cwd){
  const [png,webm]=await page.evaluate(async()=>{
    const canvas=document.createElement('canvas'),ctx=canvas.getContext('2d');
    canvas.width=160;canvas.height=90;
    ctx.fillStyle='#267468';
    ctx.fillRect(0,0,160,90);
    ctx.fillStyle='#eee6ad';
    ctx.beginPath();ctx.arc(57,42,26,0,2*Math.PI);ctx.fill();
    const chunks=[];
    const stream=canvas.captureStream(10);
    const rec=new MediaRecorder(stream,{mimeType:'video/webm;codecs=vp8'});
    rec.ondataavailable=e=>chunks.push(e.data);
    const stopped=new Promise(ok=>rec.onstop=ok);
    rec.start();
    // More than one frame so the player can start before reaching the end.
    for(let i=0;i<5;i++){
      ctx.fillRect(98+i*4,18,4,50);
      await new Promise(ok=>setTimeout(ok,105));
    }
    rec.stop();await stopped;
    stream.getTracks().forEach(track=>track.stop());
    return [canvas.toDataURL().split(',')[1],Array.from(new Uint8Array(await new Blob(chunks).arrayBuffer()))];
  });
  writeFileSync(resolve(cwd,'обложка.png'),Buffer.from(png,'base64'));
  writeFileSync(resolve(cwd,'ролик.webm'),Buffer.from(webm));
}
