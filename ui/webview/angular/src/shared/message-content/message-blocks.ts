/** Structured Markdown with a closed message-level rich projection.
 * Hostile HTML/URL-bearing images remain inert; only strictly admitted
 * MathML, SVG, checked PNG and sealed static HTML fences use the shared rich component. */
import { marked } from 'marked';
import type { RichFenceInput } from './rich/rich-projection';
import { richReferences, type RichReference } from './rich/rich-reference';
export interface TextRun { text:string; style:'plain'|'strong'|'em'|'code'|'strike'|'rich-image'; reference?:RichReference }
export interface MessageBlock {
  kind:'paragraph'|'heading'|'code'|'quote'|'list'|'table'|'rule'|'literal'|'rich';
  reference?:RichReference;
  runs:TextRun[];
  language?:string; level?:number; items?:TextRun[][]; header?:TextRun[][]; rows?:TextRun[][][];
}
type Node = {type?:string;raw?:string;text?:string;tokens?:Node[];lang?:string;depth?:number;href?:string;items?:Node[];header?:Node[];rows?:Node[][]};
const plain=(text:string,style:TextRun['style']='plain'):TextRun=>({text,style});
const fallback=(text:string):MessageBlock=>({kind:'literal',runs:[plain(text)]});
function runs(nodes:Node[],rich:ReadonlyMap<Node,RichReference>,depth=0,style:TextRun['style']='plain'):TextRun[]{
  if(depth>12)return nodes.map(n=>plain(n.raw??n.text??'',style));
  return nodes.flatMap(n=>{
    switch(n.type){
      case 'strong':return runs(n.tokens??[{text:n.text}],rich,depth+1,'strong');
      case 'em':return runs(n.tokens??[{text:n.text}],rich,depth+1,'em');
      case 'del':return runs(n.tokens??[{text:n.text}],rich,depth+1,'strike');
      case 'codespan':return [plain(n.text??'', 'code')];
      case 'br':return [plain('\n')];
      case 'image': {
        const reference=rich.get(n);
        return reference?[{text:n.text??'',style:'rich-image',reference}]:[plain(n.raw??n.text??'',style)];
      }
      case 'html':case 'link':
        // Retain literal source; never construct an untrusted href or HTML.
        return [plain(n.raw??n.text??'',style)];
      default:return [plain(n.text??n.raw??'',style)];
    }
  });
}
/** Bounded, typed presentation data, not a general-purpose HTML sanitizer. */
export function projectMessageBlocks(text:string,rich:boolean):MessageBlock[]{
  if(!rich)return [{kind:'paragraph',runs:[plain(text)]}];
  if(text.length>256*1024||new TextEncoder().encode(text).length>256*1024)return [fallback(text)];
  try{
    const nodes=marked.lexer(text,{gfm:true}) as unknown as Node[];
    if(nodes.length>1024)return [fallback(text)];
    // Collect exactly one bounded batch for this message, then allocate one immutable shared batch; parse only when displayed.
    const candidates: {node:Node;input:RichFenceInput}[]=[];
    const scan=(tokens:Node[],depth=0):void=>{
      if(depth>12)return;
      for(const token of tokens){
        if(token.type==='image'&&typeof token.href==='string')candidates.push({node:token,input:{kind:'inline-image',source:token.href,alt:token.text??''}});
        else if(['strong','em','del'].includes(token.type??''))scan(token.tokens??[],depth+1);
      }
    };
    for(const node of nodes){
      if(node.type==='code'&&/^(?:latex|tex|svg|png|html)$/i.test(node.lang??''))candidates.push({node,input:{language:node.lang,source:node.text??''}});
      else if(node.type==='paragraph'||node.type==='heading'||node.type==='text')scan(node.tokens??[]);
      else if(node.type==='table'){for(const cell of node.header??[])scan(cell.tokens??[]);for(const row of (node.rows??[]).slice(0,256))for(const cell of row)scan(cell.tokens??[]);}
    }
    const projected=richReferences(candidates.map(entry=>entry.input)), richNodes=new Map<Node,RichReference>();
    for(const [index,entry] of candidates.entries())if(projected[index])richNodes.set(entry.node,projected[index]!);
    const inline=(n:Node)=>runs(n.tokens??[{text:n.text??n.raw}],richNodes);
    let total=0;
    const out=nodes.flatMap((n):MessageBlock[]=>{
      switch(n.type){
        case 'space':return [];
        case 'heading':return [{kind:'heading',runs:inline(n),level:n.depth}];
        case 'paragraph':case 'text':return [{kind:'paragraph',runs:inline(n)}];
        case 'code':{const reference=richNodes.get(n);return reference?[{kind:'rich',runs:[],reference}]:[{kind:'code',runs:[plain(n.text??'', 'code')],language:n.lang?.slice(0,64)}];}
        case 'blockquote':return [{kind:'quote',runs:[plain(n.text??n.raw??'')]}];
        case 'hr':return [{kind:'rule',runs:[]}];
        case 'list':return [{kind:'list',runs:[],items:(n.items??[]).slice(0,256).map(i=>[plain(i.text??i.raw??'')])}];
        case 'table':return [{kind:'table',runs:[],header:(n.header??[]).map(inline),rows:(n.rows??[]).slice(0,256).map(row=>row.map(inline))}];
        default:return [fallback(n.raw??n.text??'')];
      }
    });
    for(const b of out){total+=b.runs.length+(b.items?.reduce((a,r)=>a+r.length,0)??0)+(b.header?.reduce((a,r)=>a+r.length,0)??0)+(b.rows?.reduce((a,r)=>a+r.reduce((c,x)=>c+x.length,0),0)??0);}
    return total>4000?[fallback(text)]:out;
  }catch{return [fallback(text)];}
}
