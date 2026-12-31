/** Untrusted tool/API presentation. No source markup ever enters a browser
 * parser or innerHTML. Marked and parse5 produce inert strings/ASTs; this
 * module creates a small closed set of DOM nodes and attributes. No bridge. */
import {marked} from 'marked';
import {parseFragment,type DefaultTreeAdapterTypes as T} from 'parse5';
import katex from 'katex';
const SVG='http://www.w3.org/2000/svg',MATH='http://www.w3.org/1998/Math/MathML',HTML='http://www.w3.org/1999/xhtml';
const MAX_TEXT=256*1024,MAX_NODES=4000,MAX_DEPTH=48,MAX_FORMULA=8192,MAX_PNG=160*1024,MAX_SVG=64*1024;
const encoder=new TextEncoder();
const bounded=(s:string,max:number)=>s.length<=max&&encoder.encode(s).length<=max;
const attr=(n:T.Element,name:string)=>n.attrs.find(a=>a.name===name&&!a.namespace)?.value;
const isElement=(n:T.ChildNode):n is T.Element=>'tagName' in n;
const contents=(n:T.ChildNode,depth=0):string=>depth>MAX_DEPTH?'':n.nodeName==='#text'&&'value' in n?n.value:isElement(n)?n.childNodes.map(c=>contents(c,depth+1)).join(''):'';
type Scope={doc:Document;count:number;specials:number;omitted:boolean};
class Limit extends Error{}
function count(s:Scope,depth:number){if(++s.count>MAX_NODES||depth>MAX_DEPTH)throw new Limit()}
function addText(parent:Node,value:string,s:Scope){if(!value)return;if(typeof s.doc.createTextNode==='function')parent.appendChild(s.doc.createTextNode(value));else (parent as HTMLElement).append(value)}
function el(s:Scope,tag:string){return s.doc.createElement(tag)}
function add(parent:Node,node:Node){(parent as HTMLElement).append(node)}
function note(s:Scope,value:string){const n=el(s,'span');n.className='rich-notice';n.textContent=value;return n}
function fallback(parent:Node,text:string,label:string,s:Scope){add(parent,note(s,label));const p=el(s,'pre');p.className='rich-fallback';p.textContent=text;add(parent,p)}
const htmlTags=new Set('p div section article aside span h1 h2 h3 h4 h5 h6 strong b em i del s u mark small sub sup blockquote pre code ul ol li dl dt dd table caption thead tbody tfoot tr th td hr br details summary figure figcaption kbd samp'.split(' '));
const dropTags=new Set('script style link meta base iframe frame frameset object embed portal template noscript form input button select option textarea audio video source track canvas applet'.split(' '));
const svgTags=new Set('svg g path rect circle ellipse line polygon polyline text tspan title desc'.split(' '));
const mathTags=new Set('math semantics mrow mi mn mo mtext mspace mfrac msqrt mroot msub msup msubsup munder mover munderover mtable mtr mtd menclose mphantom mpadded mstyle none mmultiscripts mprescripts'.split(' '));
const mathAttrs=new Set('display mathvariant stretchy fence separator lspace rspace minsize maxsize largeop movablelimits symmetric accent accentunder displaystyle scriptlevel mathsize mathcolor mathbackground linethickness bevelled columnalign rowalign columnspacing rowspacing rowlines columnlines notation width height depth voffset'.split(' '));
const numeric=/^[+-]?(?:\d+(?:\.\d*)?|\.\d+)(?:e[+-]?\d+)?$/i;
function numberValue(value:string,limit=100000){return numeric.test(value)&&Number.isFinite(+value)&&Math.abs(+value)<=limit}
function vector(value:string,max:number,exact?:number){const parts=value.trim().split(/[\s,]+/);return (!exact||parts.length===exact)&&parts.length>0&&parts.length<=max&&parts.every(p=>numberValue(p))}
function paint(value:string){return /^(?:#[0-9a-f]{3,8}|[a-z]{1,24}|(?:rgb|rgba|hsl|hsla)\([\d.,%+\-\s]+\))$/i.test(value)&&!/^url$/i.test(value)}
const svgNumeric=new Set('x y x1 y1 x2 y2 cx cy r rx ry width height dx dy stroke-width stroke-miterlimit font-size opacity fill-opacity stroke-opacity'.split(' '));
const svgEnums:Record<string,RegExp>={
 'stroke-linecap':/^(?:butt|round|square)$/,'stroke-linejoin':/^(?:miter|round|bevel)$/,'fill-rule':/^(?:nonzero|evenodd)$/,'text-anchor':/^(?:start|middle|end)$/,'dominant-baseline':/^(?:middle|central|hanging|alphabetic|auto)$/,'font-weight':/^(?:normal|bold|[1-9]00)$/,'font-style':/^(?:normal|italic|oblique)$/,'preserveAspectRatio':/^(?:none|x(?:Min|Mid|Max)Y(?:Min|Mid|Max)(?: (?:meet|slice))?)$/,
};
function svgAttribute(name:string,value:string,root:boolean):boolean{
 if(value.length>32768)return false;
 if(name==='viewBox'){const p=value.trim().split(/[\s,]+/);return root&&vector(value,4,4)&&+p[2]!>0&&+p[3]!>0}
 if(svgNumeric.has(name)){const dimension=root&&(name==='width'||name==='height');if(dimension&&value==='100%')return true;const v=dimension?value.replace(/px$/,''):value;if(!numberValue(v,dimension?2048:100000)||dimension&&+v<=0)return false;return name.includes('opacity')?+value>=0&&+value<=1:true}
 if(name==='fill'||name==='stroke')return paint(value);
 if(name==='font-family')return value.length<=128&&/^[a-zA-Z0-9, -]+$/.test(value);
 if(name==='points')return vector(value,4096);
 if(name==='stroke-dasharray')return value==='none'||vector(value,128);
 if(name==='d')return value.length<=32768&&/^[MmLlHhVvCcSsQqTtAaZz0-9eE.,+\-\s]+$/.test(value)&&[...value.matchAll(/[+-]?(?:\d+(?:\.\d*)?|\.\d+)(?:e[+-]?\d+)?/gi)].every(m=>numberValue(m[0]));
 if(name==='transform')return value.length<=1024&&/^(?:(?:matrix|translate|scale|rotate|skewX|skewY)\(\s*[\d.,+\-eE\s]+\)\s*,?\s*)+$/.test(value)&&[...value.matchAll(/[+-]?(?:\d+(?:\.\d*)?|\.\d+)(?:e[+-]?\d+)?/gi)].every(m=>numberValue(m[0],10000));
 return svgEnums[name]?.test(value)===true;
}
function svgTree(n:T.Element,s:Scope,depth:number,root=false):Element{
 count(s,depth);if(n.namespaceURI!==SVG||!svgTags.has(n.tagName)||(n.tagName==='svg')!==root)throw Error('SVG tag');
 const node=s.doc.createElementNS(SVG,n.tagName);
 for(const a of n.attrs){
  if(a.name==='xmlns'&&root&&a.value===SVG)continue;
  if(a.name==='version'&&root&&/^[12]\.\d$/.test(a.value))continue;
  if(a.namespace||!svgAttribute(a.name,a.value,root))throw Error('SVG attribute');node.setAttribute(a.name,a.value);
 }
 if(root&&!attr(n,'viewBox')&&(!(attr(n,'width')&&attr(n,'height'))||attr(n,'width')==='100%'||attr(n,'height')==='100%'))throw Error('SVG dimensions');
 for(const c of n.childNodes){if(isElement(c))add(node,svgTree(c,s,depth+1));else if(c.nodeName==='#text'&&'value' in c)addText(node,c.value,s)}
 if(root)node.setAttribute('class','rich-svg');return node;
}
function renderSVG(parent:Node,raw:string,s:Scope,depth:number){
 try{if(!bounded(raw,MAX_SVG))throw new Limit();const f=parseFragment(raw),nodes=f.childNodes.filter(n=>isElement(n)||n.nodeName==='#text'&&'value' in n&&n.value.trim());if(nodes.length!==1||!isElement(nodes[0]!)||nodes[0]!.tagName!=='svg')throw Error('SVG root');add(parent,svgTree(nodes[0]!,s,depth,true))}
 catch{fallback(parent,raw,'SVG 无法安全预览 / SVG preview unavailable',s)}
}
/** PNG byte identity, header, chunk lengths/CRCs and pixel bounds. Reject
 * animation, unknown chunks, trailing data, URL variants and SVG polyglots. */
function crc32(bytes:Uint8Array,begin:number,end:number){let c=0xffffffff;for(let i=begin;i<end;i++){c^=bytes[i]!;for(let j=0;j<8;j++)c=(c>>>1)^((c&1)?0xedb88320:0)}return (c^0xffffffff)>>>0}
export function checkedInlinePng(src:string):{src:string;width:number;height:number}|undefined{
 const prefix='data:image/png;base64,';if(!src.startsWith(prefix)||src.length>prefix.length+4*Math.ceil(MAX_PNG/3))return;
 const encoded=src.slice(prefix.length);if(!encoded||encoded.length%4!==0||!/^[A-Za-z0-9+/]+={0,2}$/.test(encoded))return;
 try{
  const raw=atob(encoded);if(raw.length<45||raw.length>MAX_PNG||btoa(raw)!==encoded)return;const b=Uint8Array.from(raw,c=>c.charCodeAt(0)),v=new DataView(b.buffer);
  if(![137,80,78,71,13,10,26,10].every((x,i)=>b[i]===x))return;
  let p=8,w=0,h=0,seenData=false,closedData=false,seenPalette=false,seenTransparency=false,colour=-1,depth=0,chunks=0;
  while(p+12<=b.length&&++chunks<=256){
   const n=v.getUint32(p);if(n>b.length-p-12)return;const type=raw.slice(p+4,p+8),data=p+8,end=data+n;
   if(crc32(b,p+4,end)!==v.getUint32(end))return;
   if(p===8){if(type!=='IHDR'||n!==13)return;w=v.getUint32(data);h=v.getUint32(data+4);depth=b[data+8]!;colour=b[data+9]!;const valid:Record<number,number[]>={0:[1,2,4,8,16],2:[8,16],3:[1,2,4,8],4:[8,16],6:[8,16]};if(!w||!h||w>2048||h>2048||w*h>1048576||!valid[colour]?.includes(depth)||b[data+10]!==0||b[data+11]!==0||b[data+12]!>1)return}
   else if(type==='PLTE'){if(seenData||seenPalette||!n||n%3!==0||n>768||colour===0||colour===4||colour===3&&n/3>2**depth)return;seenPalette=true}
   else if(type==='tRNS'){if(seenData||seenTransparency||colour===0&&n!==2||colour===2&&n!==6||colour===3&&(!seenPalette||!n||n>256)||colour===4||colour===6)return;seenTransparency=true}
   else if(type==='IDAT'){if(closedData||colour===3&&!seenPalette||!n)return;seenData=true}
   else if(type==='IEND'){if(n||!seenData||end+4!==b.length)return;return {src,width:w,height:h}}
   else if(!['sRGB','gAMA','cHRM','pHYs'].includes(type)||n!==({sRGB:1,gAMA:4,cHRM:32,pHYs:9} as Record<string,number>)[type])return;
   if(seenData&&type!=='IDAT')closedData=true;p=end+4;
  }
 }catch{return}
}
function image(parent:Node,src:string,alt:string,s:Scope){
 const checked=checkedInlinePng(src);if(!checked){s.omitted=true;addText(parent,alt,s);return}
 const node=el(s,'img');node.className='rich-image';node.setAttribute('alt',alt.slice(0,512));node.setAttribute('width',String(checked.width));node.setAttribute('height',String(checked.height));node.setAttribute('decoding','async');node.setAttribute('referrerpolicy','no-referrer');node.setAttribute('src',checked.src);add(parent,node)
}
function mathNode(n:T.Element,s:Scope,depth:number):Element{
 count(s,depth);if(n.namespaceURI!==MATH||!mathTags.has(n.tagName))throw Error('math node');const out=s.doc.createElementNS(MATH,n.tagName);
 for(const a of n.attrs){if(!a.namespace&&mathAttrs.has(a.name)&&a.value.length<=128&&/^[a-z0-9#.%+\-\s]+$/i.test(a.value))out.setAttribute(a.name,a.value)}
 for(const child of n.childNodes){if(isElement(child)){if(child.tagName!=='annotation')add(out,mathNode(child,s,depth+1))}else if(child.nodeName==='#text'&&'value' in child)addText(out,child.value,s)}return out;
}
function formula(parent:Node,raw:string,s:Scope,depth:number){
 try{
  if(!bounded(raw,MAX_FORMULA)||++s.specials>32||/\\(?:href|url|includegraphics|htmlClass|htmlId|htmlStyle|htmlData)\b/.test(raw))throw new Limit();
  const markup=katex.renderToString(raw.trim(),{displayMode:true,output:'mathml',throwOnError:true,trust:false,strict:'error',maxExpand:256,maxSize:10,macros:{}});
  if(!bounded(markup,MAX_SVG))throw new Limit();
  const root=parseFragment(markup);let math:T.Element|undefined;
  const find=(n:T.ChildNode,level=0)=>{if(level>8||!isElement(n))return;if(n.namespaceURI===MATH&&n.tagName==='math'){if(math)throw Error('duplicate math');math=n}else n.childNodes.forEach(c=>find(c,level+1))};root.childNodes.forEach(n=>find(n));
  if(!math)throw Error('math output');const wrap=el(s,'div');wrap.className='rich-math';add(wrap,mathNode(math,s,depth+1));add(parent,wrap)
 }catch{fallback(parent,raw,'公式无法渲染 / Formula unavailable',s)}
}
function appendHtml(parent:Node,nodes:readonly T.ChildNode[],s:Scope,depth:number,allowFence=true){
 for(const n of nodes){
  count(s,depth);
  if(n.nodeName==='#text'&&'value' in n){addText(parent,n.value,s);continue}
  if(!isElement(n))continue;
  if(n.namespaceURI===SVG){try{if(!allowFence&&n.tagName!=='svg')throw Error('SVG');if(++s.specials>32)throw new Limit();add(parent,svgTree(n,s,depth,true))}catch{s.omitted=true;add(parent,note(s,'SVG 无法安全预览 / SVG preview unavailable'))}continue}
  if(n.namespaceURI!==HTML){s.omitted=true;continue}
  if(n.tagName==='input'&&attr(n,'type')==='checkbox'&&attr(n,'disabled')!==undefined){addText(parent,attr(n,'checked')===undefined?'☐ ':'☑ ',s);continue}
  if(dropTags.has(n.tagName)){s.omitted=true;continue}
  const tag=n.tagName;
  if(tag==='img'){if(++s.specials>32){s.omitted=true;continue}image(parent,attr(n,'src')??'',attr(n,'alt')??'',s);continue}
  if(tag==='pre'&&allowFence){
   const code=n.childNodes.find(isElement);if(code?.tagName==='code'){
    const kind=attr(code,'class')?.toLowerCase(),raw=contents(code);
    if(kind==='language-latex'||kind==='language-tex'){formula(parent,raw,s,depth);continue}
    if(kind==='language-svg'){if(++s.specials<=32)renderSVG(parent,raw,s,depth);else fallback(parent,raw,'SVG 预览限制 / SVG preview limit',s);continue}
    if(kind==='language-png'){if(++s.specials<=32){const normalized=raw.trim().replace(/[\r\n\t ]+/g,'');const src=normalized.startsWith('data:')?normalized:'data:image/png;base64,'+normalized;if(checkedInlinePng(src)){image(parent,src,'PNG',s);continue}}fallback(parent,raw,'PNG 无法安全预览 / PNG preview unavailable',s);continue}
    if(kind==='language-html'){if(++s.specials<=32){const wrap=el(s,'div');wrap.className='rich-html';appendHtml(wrap,parseFragment(raw).childNodes,s,depth+1,false);add(parent,wrap)}else fallback(parent,raw,'HTML 预览限制 / HTML preview limit',s);continue}
   }
  }
  if(tag==='a'){const out=el(s,'span');out.className='rich-link-text';appendHtml(out,n.childNodes,s,depth+1,allowFence);add(parent,out);continue}
  if(!htmlTags.has(tag)){s.omitted=true;appendHtml(parent,n.childNodes,s,depth+1,allowFence);continue}
  const out=el(s,tag);
  // Preserve only bounded, non-resource layout hints. Host classes, IDs,
  // arbitrary styles, data/ARIA attributes, event handlers are never copied.
  if(tag==='ol'){const v=attr(n,'start');if(v&&/^-?\d{1,6}$/.test(v))out.setAttribute('start',v)}
  if(tag==='td'||tag==='th'){for(const k of ['colspan','rowspan']){const v=attr(n,k);if(v&&/^(?:[1-9]|1[0-2])$/.test(v))out.setAttribute(k,v)}}
  if(tag==='details'&&attr(n,'open')!==undefined)out.setAttribute('open','');
  appendHtml(out,n.childNodes,s,depth+1,allowFence);add(parent,out)
 }
}
/** Render one bounded untrusted message without touching transport, file
 * permissions, the surrounding conversation, or arbitrary scripts. */
export function renderRichContent(target:HTMLElement,text:string):void{
 const doc=target.ownerDocument??globalThis.document;target.textContent='';
 if(!doc){target.textContent=text;return}
 const s:Scope={doc,count:0,specials:0,omitted:false};if(!bounded(text,MAX_TEXT)){fallback(target,text,'预览超限，显示原文 / Preview limit; source text',s);return}const wrap=el(s,'div');wrap.className='rich-content';
 try{
  const html=marked.parse(text,{async:false,gfm:true});if(typeof html!=='string'||!bounded(html,MAX_TEXT*4))throw new Limit();
  appendHtml(wrap,parseFragment(html).childNodes,s,0);
  if(s.omitted)add(wrap,note(s,'已省略不支持或外部内容 / Unsupported or external content omitted'));
  add(target,wrap)
 }catch{target.textContent='';fallback(target,text,'预览超限或无效，显示原文 / Preview unavailable; source text',s)}
}
