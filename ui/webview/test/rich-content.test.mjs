import test from 'node:test';import assert from 'node:assert/strict';import {deflateSync} from 'node:zlib';
import {renderRichContent,checkedInlinePng} from '../dist/rich-content.js';
// Deliberately inert DOM double: no HTML parser, navigator, URL loading or
// bridge. Production parser and actual KaTeX run before constructing nodes.
class Element{
 constructor(tag,doc,ns='html'){this.tag=tag;this.ownerDocument=doc;this.ns=ns;this.children=[];this.attributes=new Map;this.className=''}
 append(...nodes){this.children.push(...nodes)} appendChild(node){this.children.push(node)}
 setAttribute(k,v){this.attributes.set(k,String(v))}
 set textContent(v){this.children=[v]} get textContent(){return this.children.map(x=>typeof x==='string'?x:x.textContent).join('')}
}
const doc={createElement:tag=>new Element(tag,doc),createElementNS:(ns,tag)=>new Element(tag,doc,ns),createTextNode:x=>x};
const render=text=>{const target=doc.createElement('article');renderRichContent(target,text);return target};
const all=root=>[root,...root.children.flatMap(c=>typeof c==='string'?[]:all(c))];
const tags=(root,tag)=>all(root).filter(n=>n.tag===tag);
const fence=(lang,body)=>'\x60\x60\x60'+lang+'\n'+body+'\n\x60\x60\x60\n';
function crc32(bytes){let c=0xffffffff;for(const b of bytes){c^=b;for(let j=0;j<8;j++)c=(c>>>1)^((c&1)?0xedb88320:0)}return (c^0xffffffff)>>>0}
function chunk(type,bytes){const begin=Buffer.alloc(4),end=Buffer.alloc(4),body=Buffer.concat([Buffer.from(type),bytes]);begin.writeUInt32BE(bytes.length);end.writeUInt32BE(crc32(body));return Buffer.concat([begin,body,end])}
function png(w=1,h=1){const header=Buffer.alloc(13);header.writeUInt32BE(w);header.writeUInt32BE(h,4);header[8]=8;header[9]=6;return Buffer.concat([Buffer.from([137,80,78,71,13,10,26,10]),chunk('IHDR',header),chunk('IDAT',deflateSync(Buffer.from([0,255,0,0,255]))),chunk('IEND',Buffer.alloc(0))])}
const data=bytes=>'data:image/png;base64,'+bytes.toString('base64');
test('actual Markdown parses emphasis, code, task list and tables in DOM',()=>{
 const r=render('# Title\n\n**粗体** and *italic* with `x<y`.\n\n- [x] done\n- [ ] pending\n\n| X | Y |\n| --- | --- |\n| 1 | 2 |\n\n'+fence('js','alert(1)'));
 for(const t of ['h1','strong','em','code','ul','li','table','th','td','pre'])assert(tags(r,t).length,t);
 assert.match(r.textContent,/☑\s+done/);assert.match(r.textContent,/☐\s+pending/);assert.equal(tags(r,'script').length,0);assert(tags(r,'pre').some(n=>n.textContent.includes('alert(1)')));
});
test('actual local KaTeX creates native MathML fraction, radical, and superscript rather than source',()=>{
 const r=render(fence('latex',String.raw`\frac{a^2}{\sqrt{b}}`));
 for(const name of ['math','mfrac','msup','msqrt'])assert.equal(tags(r,name).length,1,name);
 assert.equal(tags(r,'math')[0].ns,'http://www.w3.org/1998/Math/MathML');assert.equal(tags(r,'pre').length,0);assert(!r.textContent.includes('\\frac'));
 for(const f of [String.raw`\href{https://bad.invalid}{x}`,String.raw`\includegraphics{file:///private}`,String.raw`\def\a{\a}\a`,'\\frac{']){const bad=render(fence('latex',f));assert.equal(tags(bad,'math').length,0);assert(tags(bad,'pre').some(n=>n.textContent.includes(f)))}
});
test('simple bounded SVG is actual namespaced geometry, not injected markup or references',()=>{
 const source='<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 40"><rect x="2" y="2" width="20" height="15" fill="#123456"/><path d="M0 10L20 20" stroke="red"/><text x="30" y="20">图</text></svg>';
 for(const raw of [fence('svg',source),source]){const r=render(raw);assert.equal(tags(r,'svg').length,1);assert.equal(tags(r,'rect')[0].ns,'http://www.w3.org/2000/svg');assert.equal(tags(r,'rect')[0].attributes.get('fill'),'#123456');assert.equal(tags(r,'path').length,1);assert.match(r.textContent,/图/)}
 for(const bad of ['<script>alert(1)</script>','<foreignObject><div>evil</div></foreignObject>','<image href="https://bad.invalid/a"/>','<use href="#outside"/>','<rect fill="url(https://bad.invalid/x)"/>','<rect onload="evil()"/>','<rect style="fill:red"/>','<animate attributeName="x"/>']){const r=render(fence('svg',source.replace('</svg>',bad+'</svg>')));assert.equal(tags(r,'svg').length,0);assert(tags(r,'pre').length)}
});
test('PNG validation checks static signature, CRC, exact dimensions and base64, never external URI',()=>{
 const p=png(),src=data(p),ok=checkedInlinePng(src);assert.deepEqual(ok,{src,width:1,height:1});const r=render('![one]('+src+')\n\n'+fence('png',p.toString('base64')));assert.equal(tags(r,'img').length,2);assert(tags(r,'img').every(i=>i.attributes.get('src')===src));
 const changed=Buffer.from(p);changed[20]^=1;
 for(const bad of ['https://bad.invalid/x.png','file:///private.png','data:image/svg+xml;base64,'+p.toString('base64'),data(changed),data(png(2049,1)),data(png(1025,1025)),data(Buffer.concat([p,Buffer.from('x')])),src+'\n'])assert(!checkedInlinePng(bad),bad.slice(0,50));
});
test('inert HTML native details only; no event, source URL, unsafe tag, host authority or navigation',()=>{
 const raw='<h2>Safe</h2><details open><summary>More</summary><b>info</b></details><a href="command:litshop.openInboundMcp">link</a><img src="https://bad.invalid/pixel"><script>globalThis.pwned=1</script><iframe src="file:///private"></iframe><style>body{display:none}</style><form action="https://bad.invalid"><input name="x"></form><p id="workspace" class="toolbar" onclick="alert(1)" style="background:url(https://bad.invalid)">Text</p>';
 const r=render(fence('html',raw));assert.equal(tags(r,'h2').length,1);assert.equal(tags(r,'details')[0].attributes.get('open'),'');assert.equal(tags(r,'summary').length,1);assert.match(r.textContent,/link/);
 for(const t of ['a','script','iframe','style','form','input','img'])assert.equal(tags(r,t).length,0,t);
 assert(all(r).every(n=>[...n.attributes.keys()].every(k=>!/^on|id$|class$|style$|href$|src$|action$/i.test(k))));assert(!r.textContent.includes('globalThis.pwned'));assert.match(r.textContent,/Unsupported or external content omitted/);
 const hostile=render('<svg><foreignObject><iframe src="https://bad.invalid/"></iframe></foreignObject></svg>\n![img](../secret.png)');assert.equal(tags(hostile,'svg').length,0);assert.equal(tags(hostile,'img').length,0);
});
test('bounds and malformed rendering preserve literal source safely, plain DOM double supported',()=>{
 const source='x'.repeat(262145),r=render(source);assert(tags(r,'pre').some(p=>p.textContent===source));
 const deep='<div>'.repeat(70)+'deep'+'</div>'.repeat(70),d=render(deep);assert(tags(d,'pre').some(p=>p.textContent===deep));
 const weak={createElement:tag=>new Element(tag,weak)},target=new Element('div',weak);renderRichContent(target,'Ordinary **bold**');assert.equal(target.textContent.trim(),'Ordinary bold');
});
