import {matchArtifactIntent,type ArtifactRef,type ResearchSnapshot} from '../../../../src/contracts.js';
export interface Offer {readonly id:string;readonly projectId:string;readonly taskId:string;readonly viewRevision:number;readonly artifact:ArtifactRef;readonly beforeSha256:string}
export type Row={kind:'equal'|'remove'|'add';old?:number;next?:number;text:string;ending:'LF'|'CRLF'|'EOF'};
export type DiffCell={kind:'equal'|'remove'|'add';line:number;text:string;ending:Row['ending']};
export type ParallelRow={left:DiffCell|null;right:DiffCell|null};
export type View={kind:'diff';rows:readonly Row[];parallelRows:readonly ParallelRow[];additions:number;removals:number}|{kind:'unavailable';reason:'rows'|'cost'};
const LIMIT=64*1024,MAX_ROWS=4096,MAX_CELLS=4*1024*1024;
const hex=(s:unknown):s is string=>typeof s==='string'&&/^[0-9a-f]{64}$/.test(s);
const uuid=(s:unknown):s is string=>typeof s==='string'&&/^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/.test(s);
const rec=(v:unknown):v is Record<string,unknown>=>!!v&&typeof v==='object'&&!Array.isArray(v);
const exact=(v:Record<string,unknown>,ks:string[])=>Object.keys(v).length===ks.length&&ks.every(k=>Object.hasOwn(v,k));
function wireText(s:unknown):Uint8Array|undefined{if(typeof s!=='string'||s.length>LIMIT||s.includes('\0'))return;const b=new TextEncoder().encode(s);if(b.length>LIMIT||new TextDecoder('utf-8',{fatal:true,ignoreBOM:true}).decode(b)!==s)return;return b;}
function matches(s:ResearchSnapshot,o:Offer):boolean{return uuid(o.id)&&hex(o.beforeSha256)&&o.projectId===s.projectId&&o.taskId===s.taskId&&o.viewRevision===s.revision&&!!matchArtifactIntent(s,{version:1,type:'research.intent',projectId:s.projectId,taskId:s.taskId,expectedRevision:s.revision,requestId:'artifact-diff',command:{kind:'open_artifact',artifact:o.artifact,mode:'open'}});}
function visible(t:string):string{return t.replace(/\\|[\p{Cc}\p{Cf}\p{Zl}\p{Zp}]/gu,c=>c==='\\'?'\\\\':c==='\t'?'\\t':'\\u{'+c.codePointAt(0)!.toString(16).toUpperCase()+'}');}
function tokens(t:string):string[]{const out:string[]=[];let i=0;while(i<t.length){const j=t.indexOf('\n',i);out.push(j<0?t.slice(i):t.slice(i,j+1));if(out.length>MAX_ROWS)break;if(j<0)break;i=j+1;}return out;}
/** Display alignment, not another edit algorithm: the unchanged LCS equal
 * rows anchor both sides. Between anchors pair each side's real changes in
 * order; when one side is shorter the missing cell is explicitly null.
 * Never create a line number, text, terminator or edit for that blank cell. */
function parallelRows(rows:readonly Row[]):ParallelRow[]{
 const out:ParallelRow[]=[],removed:DiffCell[]=[],added:DiffCell[]=[];
 const cell=(r:Row,line:number):DiffCell=>({kind:r.kind,line,text:r.text,ending:r.ending});
 const flush=()=>{
  for(let i=0;i<Math.max(removed.length,added.length);i++)out.push({left:removed[i]??null,right:added[i]??null});
  removed.length=0;added.length=0;
 };
 for(const r of rows){
  if(r.kind==='equal'){flush();out.push({left:cell(r,r.old!),right:cell(r,r.next!)});}
  else if(r.kind==='remove')removed.push(cell(r,r.old!));
  else added.push(cell(r,r.next!));
 }
 flush();return out;
}
function computeDiff(before:string,after:string):View{
 const a=tokens(before),b=tokens(after);if(a.length>MAX_ROWS||b.length>MAX_ROWS)return {kind:'unavailable',reason:'rows'};
 let p=0,q=0;while(p<a.length&&p<b.length&&a[p]===b[p])p++;while(q<a.length-p&&q<b.length-p&&a[a.length-q-1]===b[b.length-q-1])q++;
 const n=a.length-p-q,m=b.length-p-q,stride=m+1;if(n&&m&&(n+1)*stride>MAX_CELLS)return {kind:'unavailable',reason:'cost'};
 const rows:Row[]=[];let additions=0,removals=0;
 const emit=(kind:Row['kind'],i:number|undefined,j:number|undefined)=>{const raw=i===undefined?b[j!]!:a[i]!,ending=raw.endsWith('\r\n')?'CRLF':raw.endsWith('\n')?'LF':'EOF',body=ending==='CRLF'?raw.slice(0,-2):ending==='LF'?raw.slice(0,-1):raw;rows.push({kind,...(i===undefined?{}:{old:i+1}),...(j===undefined?{}:{next:j+1}),text:visible(body),ending});if(kind==='add')additions++;if(kind==='remove')removals++;};
 for(let i=0;i<p;i++)emit('equal',i,i);
 if(!n||!m){for(let i=0;i<n;i++)emit('remove',p+i,undefined);for(let j=0;j<m;j++)emit('add',undefined,p+j);}
 else{const ids=new Map<string,number>();const intern=(x:string)=>{let id=ids.get(x);if(id===undefined){id=ids.size;ids.set(x,id);}return id;};const aa=a.slice(p,p+n).map(intern),bb=b.slice(p,p+m).map(intern),d=new Uint16Array((n+1)*stride);
 for(let i=n-1;i>=0;i--)for(let j=m-1;j>=0;j--)d[i*stride+j]=aa[i]===bb[j]?1+d[(i+1)*stride+j+1]!:Math.max(d[(i+1)*stride+j]!,d[i*stride+j+1]!);
 let i=0,j=0;while(i<n||j<m){if(i<n&&j<m&&aa[i]===bb[j])emit('equal',p+i++,p+j++);else if(i<n&&(j===m||d[(i+1)*stride+j]!>=d[i*stride+j+1]!))emit('remove',p+i++,undefined);else emit('add',undefined,p+j++);}}
 for(let k=0;k<q;k++)emit('equal',a.length-q+k,b.length-q+k);return {kind:'diff',rows,parallelRows:parallelRows(rows),additions,removals};}
export async function decodeOwnerDiff(s:ResearchSnapshot,o:Offer,raw:unknown):Promise<View|undefined>{if(!matches(s,o)||!rec(raw)||!exact(raw,['offerId','beforeText','afterText'])||raw.offerId!==o.id)return;const before=raw.beforeText,after=raw.afterText,aa=wireText(before),bb=wireText(after);if(typeof before!=='string'||typeof after!=='string'||!aa||!bb||!globalThis.crypto?.subtle)return;const expectedOld=o.beforeSha256,expectedNew=o.artifact.file.sha256;try{const digest=async(b:Uint8Array)=>Array.from(new Uint8Array(await crypto.subtle.digest('SHA-256',b as BufferSource)),v=>v.toString(16).padStart(2,'0')).join('');const [oldHash,newHash]=await Promise.all([digest(aa),digest(bb)]);if(oldHash!==expectedOld||newHash!==expectedNew)return;return computeDiff(before,after);}catch{return;}}
