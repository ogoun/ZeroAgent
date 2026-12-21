const graph=document.querySelector("script[data-en][data-ru]").dataset;
const [main,...preload]=graph[document.documentElement.lang==="ru"?"ru":"en"].split(" ");
const url=src=>new URL(src,document.baseURI).href;
for(const src of preload)document.head.append(Object.assign(document.createElement("link"),{rel:"modulepreload",href:url(src)}));
await import(url(main));
