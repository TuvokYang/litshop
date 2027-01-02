/** A deliberately inert subset of the existing Marked parsing workflow.
 * Never insert model HTML, remote URLs, MathML or SVG into Angular's DOM.
 * The complex rich-content.ts closed DOM renderer needs a separate migration. */
import { marked } from 'marked';
export interface TextRun { text:string; style:'plain'|'strong'|'em'|'code'|'strike' }
export interface MessageBlock {
  kind:'paragraph'|'heading'|'code'|'quote'|'list'|'table'|'rule'|'literal';
  runs:TextRun[];
  language?:string; level?:number; items?:TextRun[][]; header?:TextRun[][]; rows?:TextRun[][][];
}
type Node = {type?:string;raw?:string;text?:string;tokens?:Node[];lang?:string;depth?:number;items?:Node[];header?:Node[];rows?:Node[][]};
const plain=(text:string,style:TextRun['style']='plain'):TextRun=>({text,style});
const fallback=(text:string):MessageBlock=>({kind:'literal',runs:[plain(text)]});
function runs(nodes:Node[],depth=0,style:TextRun['style']='plain'):TextRun[]{
  if(depth>12)return nodes.map(n=>plain(n.raw??n.text??'',style));
  return nodes.flatMap(n=>{
    switch(n.type){
      case 'strong':return runs(n.tokens??[{text:n.text}],depth+1,'strong');
      case 'em':return runs(n.tokens??[{text:n.text}],depth+1,'em');
      case 'del':return runs(n.tokens??[{text:n.text}],depth+1,'strike');
      case 'codespan':return [plain(n.text??'', 'code')];
      case 'br':return [plain('\n')];
      case 'image':case 'html':case 'link':
        // Retain literal source; never construct an image URL, href or HTML.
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
    const inline=(n:Node)=>runs(n.tokens??[{text:n.text??n.raw}]);
    let total=0;
    const out=nodes.flatMap((n):MessageBlock[]=>{
      switch(n.type){
        case 'space':return [];
        case 'heading':return [{kind:'heading',runs:inline(n),level:n.depth}];
        case 'paragraph':case 'text':return [{kind:'paragraph',runs:inline(n)}];
        case 'code':return [{kind:'code',runs:[plain(n.text??'', 'code')],language:n.lang?.slice(0,64)}];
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
