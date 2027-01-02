/** Closed presentation of untrusted fenced content. Keep these bounds and
 * grammars equal to src/rich-content.ts. No source markup is sent to a
 * browser parser, DOM sanitizer bypass, URL resolver, or script execution. */
import katex from 'katex';
import {parseFragment,type DefaultTreeAdapterTypes as T} from 'parse5';
import {checkedInlinePng} from '../../../../../src/rich-content.js';

const SVG='http://www.w3.org/2000/svg',MATH='http://www.w3.org/1998/Math/MathML';
const MAX_TEXT=256*1024,MAX_NODES=4000,MAX_DEPTH=48,MAX_FORMULA=8192,MAX_SVG=64*1024,MAX_SPECIALS=32;
const encoder=new TextEncoder();
const bounded=(s:string,max:number)=>s.length<=max&&encoder.encode(s).length<=max;
const attr=(n:T.Element,name:string)=>n.attrs.find(a=>a.name===name&&!a.namespace)?.value;
const isElement=(n:T.ChildNode):n is T.Element=>'tagName' in n;
const svgTags=new Set('svg g path rect circle ellipse line polygon polyline text tspan title desc'.split(' '));
const mathTags=new Set('math semantics mrow mi mn mo mtext mspace mfrac msqrt mroot msub msup msubsup munder mover munderover mtable mtr mtd menclose mphantom mpadded mstyle none mmultiscripts mprescripts'.split(' '));
const mathAttrs=new Set('display mathvariant stretchy fence separator lspace rspace minsize maxsize largeop movablelimits symmetric accent accentunder displaystyle scriptlevel mathsize mathcolor mathbackground linethickness bevelled columnalign rowalign columnspacing rowspacing rowlines columnlines notation width height depth voffset'.split(' '));
const numeric=/^[+-]?(?:\d+(?:\.\d*)?|\.\d+)(?:e[+-]?\d+)?$/i;
function numberValue(value:string,limit=100000){return numeric.test(value)&&Number.isFinite(+value)&&Math.abs(+value)<=limit;}
function vector(value:string,max:number,exact?:number){const parts=value.trim().split(/[\s,]+/);return (!exact||parts.length===exact)&&parts.length>0&&parts.length<=max&&parts.every(p=>numberValue(p));}
function paint(value:string){return /^(?:#[0-9a-f]{3,8}|[a-z]{1,24}|(?:rgb|rgba|hsl|hsla)\([\d.,%+\-\s]+\))$/i.test(value)&&!/^url$/i.test(value);}
const svgNumeric=new Set('x y x1 y1 x2 y2 cx cy r rx ry width height dx dy stroke-width stroke-miterlimit font-size opacity fill-opacity stroke-opacity'.split(' '));
const svgEnums:Record<string,RegExp>={
 'stroke-linecap':/^(?:butt|round|square)$/,'stroke-linejoin':/^(?:miter|round|bevel)$/,'fill-rule':/^(?:nonzero|evenodd)$/,'text-anchor':/^(?:start|middle|end)$/,'dominant-baseline':/^(?:middle|central|hanging|alphabetic|auto)$/,'font-weight':/^(?:normal|bold|[1-9]00)$/,'font-style':/^(?:normal|italic|oblique)$/,'preserveAspectRatio':/^(?:none|x(?:Min|Mid|Max)Y(?:Min|Mid|Max)(?: (?:meet|slice))?)$/,
};
function svgAttribute(name:string,value:string,root:boolean):boolean{
 if(value.length>32768)return false;
 if(name==='viewBox'){const p=value.trim().split(/[\s,]+/);return root&&vector(value,4,4)&&+p[2]!>0&&+p[3]!>0;}
 if(svgNumeric.has(name)){const dimension=root&&(name==='width'||name==='height');if(dimension&&value==='100%')return true;const v=dimension?value.replace(/px$/,''):value;if(!numberValue(v,dimension?2048:100000)||dimension&&+v<=0)return false;return name.includes('opacity')?+value>=0&&+value<=1:true;}
 if(name==='fill'||name==='stroke')return paint(value);
 if(name==='font-family')return value.length<=128&&/^[a-zA-Z0-9, -]+$/.test(value);
 if(name==='points')return vector(value,4096);
 if(name==='stroke-dasharray')return value==='none'||vector(value,128);
 if(name==='d')return value.length<=32768&&/^[MmLlHhVvCcSsQqTtAaZz0-9eE.,+\-\s]+$/.test(value)&&[...value.matchAll(/[+-]?(?:\d+(?:\.\d*)?|\.\d+)(?:e[+-]?\d+)?/gi)].every(m=>numberValue(m[0]));
 if(name==='transform')return value.length<=1024&&/^(?:(?:matrix|translate|scale|rotate|skewX|skewY)\(\s*[\d.,+\-eE\s]+\)\s*,?\s*)+$/.test(value)&&[...value.matchAll(/[+-]?(?:\d+(?:\.\d*)?|\.\d+)(?:e[+-]?\d+)?/gi)].every(m=>numberValue(m[0],10000));
 return Object.hasOwn(svgEnums,name)&&svgEnums[name]?.test(value)===true;
}
interface Budget{count:number;specials:number}
function count(budget:Budget,depth:number){if(++budget.count>MAX_NODES||depth>MAX_DEPTH)throw Error('preview limit');}
export interface SafeTree {readonly namespace:typeof SVG|typeof MATH;readonly tag:string;readonly attributes:readonly(readonly[string,string])[];readonly children:readonly(SafeTree|string)[]}
const issuedTrees=new WeakSet<object>(),issuedProjections=new WeakSet<object>();
function tree(namespace:SafeTree['namespace'],tag:string,attributes:[string,string][],children:(SafeTree|string)[]):SafeTree{
 const node=Object.freeze({namespace,tag,attributes:Object.freeze(attributes.map(pair=>Object.freeze(pair))),children:Object.freeze(children)});
 issuedTrees.add(node);return node;
}
/** Directives accept only immutable, internally issued trees, not model-supplied
 * typed objects. The proved namespace/tag/attribute rules can't be bypassed
 * by a cast or mutation of a projection. */
export function isIssuedTree(value:unknown):value is SafeTree{return !!value&&typeof value==='object'&&issuedTrees.has(value);}
function svgTree(n:T.Element,budget:Budget,depth:number,root=false):SafeTree{
 count(budget,depth);if(n.namespaceURI!==SVG||!svgTags.has(n.tagName)||(n.tagName==='svg')!==root)throw Error('SVG tag');
 const attrs:[string,string][]=[];
 for(const a of n.attrs){
  if(a.name==='xmlns'&&root&&a.value===SVG)continue;
  if(a.name==='version'&&root&&/^[12]\.\d$/.test(a.value))continue;
  if(a.namespace||!svgAttribute(a.name,a.value,root))throw Error('SVG attribute');attrs.push([a.name,a.value]);
 }
 if(root&&!attr(n,'viewBox')&&(!(attr(n,'width')&&attr(n,'height'))||attr(n,'width')==='100%'||attr(n,'height')==='100%'))throw Error('SVG dimensions');
 const children:(SafeTree|string)[]=[];
 for(const c of n.childNodes){if(isElement(c))children.push(svgTree(c,budget,depth+1));else if(c.nodeName==='#text'&&'value' in c)children.push(c.value);}
 if(root)attrs.push(['class','rich-svg']);
 return tree(SVG,n.tagName,attrs,children);
}
function parseSVG(raw:string,budget:Budget):SafeTree{
 if(!bounded(raw,MAX_SVG))throw Error('SVG limit');
 const f=parseFragment(raw),nodes=f.childNodes.filter(n=>isElement(n)||n.nodeName==='#text'&&'value' in n&&n.value.trim());
 if(nodes.length!==1||!isElement(nodes[0]!)||nodes[0]!.tagName!=='svg')throw Error('SVG root');
 return svgTree(nodes[0]!,budget,0,true);
}
function mathTree(n:T.Element,budget:Budget,depth:number):SafeTree{
 count(budget,depth);if(n.namespaceURI!==MATH||!mathTags.has(n.tagName))throw Error('MathML tag');
 const attrs:[string,string][]=[];
 for(const a of n.attrs)if(!a.namespace&&mathAttrs.has(a.name)&&a.value.length<=128&&/^[a-z0-9#.%+\-\s]+$/i.test(a.value))attrs.push([a.name,a.value]);
 const children:(SafeTree|string)[]=[];
 for(const c of n.childNodes){if(isElement(c)){if(c.tagName!=='annotation')children.push(mathTree(c,budget,depth+1));}else if(c.nodeName==='#text'&&'value' in c)children.push(c.value);}
 return tree(MATH,n.tagName,attrs,children);
}
function parseFormula(raw:string,budget:Budget):SafeTree{
 if(!bounded(raw,MAX_FORMULA)||/\\(?:href|url|includegraphics|htmlClass|htmlId|htmlStyle|htmlData)\b/.test(raw))throw Error('formula limit');
 const markup=katex.renderToString(raw.trim(),{displayMode:true,output:'mathml',throwOnError:true,trust:false,strict:'error',maxExpand:256,maxSize:10,macros:{}});
 if(!bounded(markup,MAX_SVG))throw Error('formula limit');
 const fragment=parseFragment(markup);let math:T.Element|undefined;
 const find=(n:T.ChildNode,level=0)=>{
  if(level>8||!isElement(n))return;
  if(n.namespaceURI===MATH&&n.tagName==='math'){if(math)throw Error('duplicate MathML');math=n;}
  else n.childNodes.forEach(c=>find(c,level+1));
 };
 fragment.childNodes.forEach(n=>find(n));
 if(!math)throw Error('MathML output');
 return mathTree(math,budget,0);
}
export type RichProjection=
 |{readonly kind:'math'|'svg';readonly tree:SafeTree}
 |{readonly kind:'png';readonly image:{readonly src:string;readonly width:number;readonly height:number;readonly alt:string}}
 |{readonly kind:'source';readonly source:string;readonly notice:string}
 |{readonly kind:'code';readonly source:string;readonly language?:string};
export interface RichFenceInput {readonly source:string;readonly language?:string;readonly kind?:'fence'|'inline-image';readonly alt?:string}
function issue<T extends RichProjection>(projection:T):T{Object.freeze(projection);issuedProjections.add(projection);return projection;}
const literal=(source:string,notice:string)=>issue({kind:'source',source,notice});
const code=(input:RichFenceInput)=>issue({kind:'code',source:input.source,language:input.language});
export function verifiedProjection(value:RichProjection):RichProjection{
 return value&&typeof value==='object'&&issuedProjections.has(value)?value:literal('','预览不可用 / Preview unavailable');
}
/** Call exactly once per message with its fenced code blocks in original
 * order. A shared bound limits all rich specials and tree nodes together. */
export function projectRichFences(inputs:readonly RichFenceInput[]):readonly RichProjection[]{
 let bytes=0;
 if(inputs.length>1024)return inputs.map(entry=>literal(entry.source,'预览超限，显示原文 / Preview limit; source text'));
 for(const entry of inputs){if(entry.source.length>MAX_TEXT||entry.alt&&entry.alt.length>MAX_TEXT)bytes=MAX_TEXT+1;else bytes+=encoder.encode(entry.source).length+(entry.alt?encoder.encode(entry.alt).length:0);if(bytes>MAX_TEXT)return inputs.map(entry=>literal(entry.source,'预览超限，显示原文 / Preview limit; source text'));}
 const budget:Budget={count:0,specials:0};
 return inputs.map(entry=>{
  const raw=entry.source,language=entry.language?.toLowerCase();
  if(entry.kind==='inline-image'){
   if(++budget.specials>MAX_SPECIALS)return literal(entry.alt??'','预览超限 / Preview limit');
   const checked=checkedInlinePng(raw);
   return checked?issue({kind:'png',image:Object.freeze({...checked,alt:(entry.alt??'').slice(0,512)})}):literal(entry.alt??'','已省略不支持或外部内容 / Unsupported or external content omitted');
  }
  if(!['latex','tex','svg','png','html'].includes(language??''))return code(entry);
  if(++budget.specials>MAX_SPECIALS||budget.count>=MAX_NODES)return literal(raw,'预览超限，显示原文 / Preview limit; source text');
  try{
   if(language==='latex'||language==='tex')return issue({kind:'math',tree:parseFormula(raw,budget)});
   if(language==='svg')return issue({kind:'svg',tree:parseSVG(raw,budget)});
   if(language==='png'){
    const normalized=raw.trim().replace(/[\r\n\t ]+/g,''),src=normalized.startsWith('data:')?normalized:'data:image/png;base64,'+normalized,checked=checkedInlinePng(src);
    if(!checked)throw Error('PNG invalid');
    return issue({kind:'png',image:Object.freeze({...checked,alt:'PNG'})});
   }
   return literal(raw,'HTML 原文 / HTML source');
  }catch{
   return literal(raw,language==='latex'||language==='tex'?'公式无法渲染 / Formula unavailable':language==='svg'?'SVG 无法安全预览 / SVG preview unavailable':'PNG 无法安全预览 / PNG preview unavailable');
  }
 });
}
