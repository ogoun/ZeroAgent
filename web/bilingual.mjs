// Produce an external bootstrap so script-src 'self' works without inline code.
// Keep the two Vite entry graphs isolated, including module preloads.
import { readFileSync, writeFileSync, unlinkSync } from 'node:fs';

function bootstrap(root, ruDir, page = 'index.html', boot = 'start.js') {
  function entry(directory) {
    const html = readFileSync(root + directory + page, 'utf8');
    const script = /<script type="module"[^>]+src="([^"]+)"[^>]*><\/script>/;
    const link = /[ \t]*<link rel="modulepreload"[^>]+href="([^"]+)"[^>]*>\r?\n?/g;
    const url = src => directory ? directory + src.replace(/^\.?\//,'') : src;
    const src = html.match(script)?.[1];
    if (!src) throw new Error('Missing Vite entry in ' + page);
    return {
      main: url(src),
      imports: Array.from(html.matchAll(link), m => url(m[1])),
      html: html.replace(link, '')
    };
  }
  const en = entry('');
  const ru = entry(ruDir);
  // Preserve the whitespace in Svelte's character table even when an editor
  // trims trailing tabs in the generated files.
  for (const dir of ['',ruDir]) {
    const js = root + dir + 'app.js';
    const source = readFileSync(js, 'utf8');
    writeFileSync(js, source.replace('[...` \t\n', '[...` \\t\\n'));
  }
  const data = ({main,imports}) => {
    const urls = [main, ...imports];
    if (urls.some(url=>!/^\.?\/?[\w/.-]+\.js$/.test(url))) throw new Error('Invalid entry filename');
    return urls.join(' ');
  };
  writeFileSync(root + boot, [
    'const graph=document.querySelector("script[data-en][data-ru]").dataset;',
    'const [main,...preload]=graph[document.documentElement.lang==="ru"?"ru":"en"].split(" ");',
    'const url=src=>new URL(src,document.baseURI).href;',
    'for(const src of preload)document.head.append(Object.assign(document.createElement("link"),{rel:"modulepreload",href:url(src)}));',
    'await import(url(main));',
    ''
  ].join('\n'));
  const tag = '<script type="module" src="./'+boot+'" data-en="'+data(en)+'" data-ru="'+data(ru)+'"></script>';
  writeFileSync(root + page, en.html.replace(/<script type="module"[^>]*><\/script>/, tag));
  unlinkSync(root + ruDir + page);
}

const assets='../crates/zero-agent/src/ui/assets/';
bootstrap(assets, 'ru/');
// The viewer and its worker are shared by both locales and loaded only for PDFs.
for(const name of ['pdf','pdf.worker']){
  const code=readFileSync('node_modules/pdfjs-dist/build/'+name+'.min.mjs','utf8');
  writeFileSync(assets+name+'.js',code.replace(/[ \t]+$/gm,''));
}
writeFileSync(assets+'pdf-license.txt',readFileSync('node_modules/pdfjs-dist/LICENSE','utf8').replace(/[ \t]+$/gm,''));
