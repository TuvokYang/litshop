// Same normalized presentation boundary as native lsp_editor_projection.rs.
// No URI, process, document text, workspace or host authorization on the wire.
// A real owner maps its private LSP stamp to a fresh opaque presentation token.
export interface LanguageStamp{documentId:string;serverEpoch:string;version:number;revision:number}
export interface Utf16Position{line:number;character:number}
export interface Utf16Range{start:Utf16Position;end:Utf16Position}
export interface ByteRange{start:number;end:number}
export type Severity='error'|'warning'|'info'|'hint';
export interface LanguageDiagnostic{range:Utf16Range;bytes:ByteRange;severity:Severity|null;message:string;source:string|null;code:string|null}
export interface LanguageToken{range:Utf16Range;bytes:ByteRange;tokenType:string;modifiers:string[]}
export interface LanguageHover{range:Utf16Range;bytes:ByteRange;text:string}
export interface TokenEdit{start:number;deleteCount:number;tokens:LanguageToken[]}
export type LanguageUpdate={kind:'diagnostics';items:LanguageDiagnostic[]|null}|{kind:'semanticTokens';tokens:LanguageToken[]|null;resultId:string|null}|{kind:'semanticDelta';baseResultId:string;resultId:string;edits:TokenEdit[]}|{kind:'hover';item:LanguageHover|null};
export interface LanguageFrame{stamp:LanguageStamp;sequence:number;update:LanguageUpdate}
const MAX_BYTES=2*1024*1024,MAX_TOKENS=32768,MAX_DIAGNOSTICS=1024,MAX_LINES=50000;
const record=(v:unknown):v is Record<string,unknown>=>!!v&&typeof v==='object'&&!Array.isArray(v);
const keys=(v:Record<string,unknown>,k:string[])=>k.length===Object.keys(v).length&&k.every(x=>Object.hasOwn(v,x));
const natural=(v:unknown):v is number=>typeof v==='number'&&Number.isSafeInteger(v)&&v>=0;
const positive=(v:unknown):v is number=>natural(v)&&v>0;
const bytes=(s:string)=>new TextEncoder().encode(s).length;
const scalarText=(x:unknown,max:number):x is string=>typeof x==='string'&&x.length>0&&bytes(x)<=max&&!/[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f-\u009f]|[\uD800-\uDFFF]/u.test(x);
const ident=(x:unknown):x is string=>typeof x==='string'&&/^[A-Za-z0-9_.-]{1,64}$/.test(x);
const opaque=(x:unknown):x is string=>typeof x==='string'&&/^[A-Za-z0-9_-]{16,96}$/.test(x);
const resultId=(x:unknown):x is string=>scalarText(x,256)&&!/[\n\r\t]/.test(x);
function stamp(x:unknown):LanguageStamp|undefined{
 if(!record(x)||!keys(x,['documentId','serverEpoch','version','revision'])||!opaque(x.documentId)||!opaque(x.serverEpoch)||!positive(x.version)||x.version>2147483647||!positive(x.revision))return;
 return {documentId:x.documentId,serverEpoch:x.serverEpoch,version:x.version,revision:x.revision};
}
const same=(a:LanguageStamp,b:LanguageStamp)=>a.documentId===b.documentId&&a.serverEpoch===b.serverEpoch&&a.version===b.version&&a.revision===b.revision;
function position(x:unknown):Utf16Position|undefined{
 if(!record(x)||!keys(x,['line','character'])||!natural(x.line)||x.line>4294967295||!natural(x.character)||x.character>4294967295)return;
 return {line:x.line,character:x.character}
}
export class LanguageTextSnapshot{
 private readonly lines:{text:string;byte:number}[]=[];
 constructor(readonly text:string){
  if(bytes(text)>MAX_BYTES||/[\uD800-\uDFFF]/u.test(text))throw Error('Invalid language document');
  let end=0,base=0;
  const lines=text.split(/(\r\n|\r|\n)/);
  if((lines.length+1)/2>MAX_LINES)throw Error('Language line limit');
  for(let i=0;i<lines.length;i+=2){
   const line=lines[i]??'',ending=lines[i+1]??'';
   this.lines.push({text:line,byte:base});
   end+=line.length+ending.length;base+=bytes(line)+ending.length;
  }
  if(end!==text.length)throw Error('Language source changed');
 }
 coordinate(p:Utf16Position):{byte:number;scalar:number}|undefined{
  if(!position(p))return;
  const line=this.lines[p.line];if(!line)return;
  let units=0,offset=line.byte,scalar=0;
  for(const c of line.text){if(units===p.character)return {byte:offset,scalar};units+=c.length;if(units>p.character)return;offset+=bytes(c);scalar++}
  return units===p.character?{byte:offset,scalar}:undefined;
 }
 range(range:unknown,br:unknown):{range:Utf16Range;bytes:ByteRange}|undefined{
  if(!record(range)||!keys(range,['start','end'])||!record(br)||!keys(br,['start','end'])||!natural(br.start)||!natural(br.end))return;
  const start=position(range.start),end=position(range.end);
  if(!start||!end)return;
  const a=this.coordinate(start),z=this.coordinate(end);
  if(!a||!z||a.byte>z.byte||a.byte!==br.start||z.byte!==br.end)return;
  return {range:{start,end},bytes:{start:br.start,end:br.end}};
 }
}
function decodeDiagnostic(x:unknown,source:LanguageTextSnapshot):LanguageDiagnostic|undefined{
 if(!record(x)||!keys(x,['range','bytes','severity','message','source','code'])||
 (x.severity!==null&&x.severity!=='hint'&&x.severity!=='info'&&x.severity!=='warning'&&x.severity!=='error')||
 !scalarText(x.message,8192)||(x.source!==null&&!scalarText(x.source,128))||(x.code!==null&&!scalarText(x.code,128)))return;
 const r=source.range(x.range,x.bytes);
 if(r)return {...r,severity:x.severity,message:x.message,source:x.source,code:x.code};
}
function decodeToken(x:unknown,source:LanguageTextSnapshot):LanguageToken|undefined{
 if(!record(x)||!keys(x,['range','bytes','tokenType','modifiers'])||!ident(x.tokenType)||!Array.isArray(x.modifiers)||x.modifiers.length>32||!x.modifiers.every(ident))return;
 const r=source.range(x.range,x.bytes);
 if(r&&r.bytes.start<r.bytes.end&&r.range.start.line===r.range.end.line)return {...r,tokenType:x.tokenType,modifiers:[...x.modifiers]};
}
function decodeTokens(raw:unknown,source:LanguageTextSnapshot):LanguageToken[]|undefined{
 if(!Array.isArray(raw)||raw.length>MAX_TOKENS)return;
 let end=0,total=0;const out:LanguageToken[]=[];
 for(const v of raw){
  const t=decodeToken(v,source);if(!t||t.bytes.start<end)return;
  total+=bytes(t.tokenType)+t.modifiers.reduce((n,m)=>n+bytes(m),0);
  if(total>MAX_BYTES)return;
  out.push(t);end=t.bytes.end;
 }
 return out;
}
export function plainLanguageText(text:string){return text.replace(/[\u0000-\u0008\u000b-\u001f\u007f-\u009f\u200e\u200f\u202a-\u202e\u2066-\u2069]/g,'�')}
export class LanguageProjection{
 private sequence=0;private readonly binding:LanguageStamp;private readonly source:LanguageTextSnapshot;
 private diagnosticItems:LanguageDiagnostic[]|null=null;private semantic:LanguageToken[]|null=null;
 private tokenResult:string|null=null;private hoverItem:LanguageHover|null=null;
 constructor(binding:LanguageStamp,text:string){
  const checked=stamp(binding);if(!checked)throw Error('Invalid editor binding');
  this.binding=checked;this.source=new LanguageTextSnapshot(text);
 }
 current(binding:LanguageStamp,text:string){return same(this.binding,binding)&&text===this.source.text}
 // A renderer receives data only against the actual current buffer/stamp.
 view(binding:LanguageStamp,text:string):{sequence:number;diagnostics:readonly LanguageDiagnostic[]|null;tokens:readonly LanguageToken[]|null}|undefined{
  if(!this.current(binding,text))return;
  // Freeze normalized data, not the caller's wire object. A renderer
  // cannot mutate a validated projection that another line will consume.
  const freeze=(v:LanguageDiagnostic|LanguageToken)=>{Object.freeze(v.range.start);Object.freeze(v.range.end);Object.freeze(v.range);Object.freeze(v.bytes);if('modifiers' in v)Object.freeze(v.modifiers);Object.freeze(v)};
  if(this.diagnosticItems&&!Object.isFrozen(this.diagnosticItems)){for(const d of this.diagnosticItems)freeze(d);Object.freeze(this.diagnosticItems)}
  if(this.semantic&&!Object.isFrozen(this.semantic)){for(const t of this.semantic)freeze(t);Object.freeze(this.semantic)}
  return {sequence:this.sequence,diagnostics:this.diagnosticItems,tokens:this.semantic};
 }
 get frameSequence(){return this.sequence}
 apply(currentText:string,raw:unknown):boolean{
  if(!record(raw)||!keys(raw,['stamp','sequence','update'])||!positive(raw.sequence)||raw.sequence<=this.sequence)return false;
  const binding=stamp(raw.stamp),u=raw.update;
  if(!binding||!this.current(binding,currentText)||!record(u))return false;
  switch(u.kind){
   case 'diagnostics':{
    if(!keys(u,['kind','items']))return false;
    if(u.items===null){this.diagnosticItems=null;break}
    if(!Array.isArray(u.items)||u.items.length>MAX_DIAGNOSTICS)return false;
    const out:LanguageDiagnostic[]=[];let total=0;
    for(const raw of u.items){const d=decodeDiagnostic(raw,this.source);if(!d)return false;total+=bytes(d.message)+bytes(d.source??'')+bytes(d.code??'');if(total>MAX_BYTES)return false;out.push(d)}
    this.diagnosticItems=out;break;
   }
   case 'semanticTokens':{
    if(!keys(u,['kind','tokens','resultId'])||(u.resultId!==null&&!resultId(u.resultId)))return false;
    if(u.tokens===null){if(u.resultId!==null)return false;this.semantic=null;this.tokenResult=null;break}
    const next=decodeTokens(u.tokens,this.source);if(!next)return false;this.semantic=next;this.tokenResult=u.resultId;break;
   }
   case 'semanticDelta':{
    if(!keys(u,['kind','baseResultId','resultId','edits'])||!resultId(u.baseResultId)||!resultId(u.resultId)||u.baseResultId===u.resultId||this.tokenResult!==u.baseResultId||!this.semantic||!Array.isArray(u.edits)||!u.edits.length||u.edits.length>128)return false;
    const edits:TokenEdit[]=[];let previousEnd=0,total=this.semantic.length;
    for(const edit of u.edits){
     if(!record(edit)||!keys(edit,['start','deleteCount','tokens'])||!natural(edit.start)||!natural(edit.deleteCount)||edit.start<previousEnd||edit.start+edit.deleteCount>this.semantic.length)return false;
     const tokens=decodeTokens(edit.tokens,this.source);if(!tokens)return false;
     total+=tokens.length-edit.deleteCount;if(total>MAX_TOKENS)return false;
     previousEnd=edit.start+edit.deleteCount;edits.push({start:edit.start,deleteCount:edit.deleteCount,tokens});
    }
    const next=[...this.semantic];for(const e of edits.reverse())next.splice(e.start,e.deleteCount,...e.tokens);
    const validated=decodeTokens(next,this.source);if(!validated)return false;
    this.semantic=validated;this.tokenResult=u.resultId;break;
   }
   case 'hover':{
    if(!keys(u,['kind','item']))return false;
    if(u.item===null){this.hoverItem=null;break}
    const item=u.item;
    if(!record(item)||!keys(item,['range','bytes','text'])||!scalarText(item.text,8192))return false;
    const r=this.source.range(item.range,item.bytes);if(!r)return false;
    this.hoverItem={...r,text:item.text};break;
   }
   default:return false;
  }
  this.sequence=raw.sequence;return true;
 }
 // Owner calls with its actual current stamp/text; no cached HTML or links.
 hoverTextAt(binding:LanguageStamp,text:string,offset:number):string|undefined{
  if(!this.current(binding,text)||!natural(offset))return;
  const contains=(b:ByteRange)=>b.start===b.end?offset===b.start:b.start<=offset&&offset<b.end;
  const messages=(this.diagnosticItems??[]).filter(d=>contains(d.bytes)).slice(0,4).map(d=>plainLanguageText(d.message));
  if(this.hoverItem&&contains(this.hoverItem.bytes))messages.push(plainLanguageText(this.hoverItem.text));
  return messages.length?messages.join('\n\n'):undefined;
 }
}
