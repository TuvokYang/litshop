// Future native source-selection adapter. Deliberately NOT registered as a
// command or owner capability until an actual daemon issues the exact display
// receipt below. No workspace path, document URI or raw IDs from WebView.
import {createHash} from 'node:crypto';
import type {TextEditor} from 'vscode';
import type {MessageInitShape} from '@bufbuild/protobuf';
import {NativeResidentClaimSourceSchema} from '../../../crates/litshop-rpc/proto/generated/ts/litshop/application/v1/application_pb';
const MAX_EDITOR_BYTES=16*1024*1024,MAX_QUOTE_BYTES=16*1024;
const id=(v:unknown):v is string=>typeof v==='string'&&/^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/.test(v)&&v!=='00000000-0000-0000-0000-000000000000';
const sha=(v:unknown):v is string=>typeof v==='string'&&/^[a-f0-9]{64}$/.test(v);
const u64=(v:bigint)=>v>0n&&v<=18446744073709551615n;
const digest=(bytes:Uint8Array)=>createHash('sha256').update(bytes).digest('hex');
function localFileUri(uri:string){
 try{const value=new URL(uri);return value.protocol==='file:'&&value.host===''&&value.username===''&&value.password===''&&!value.search&&!value.hash&&value.pathname.startsWith('/')&&value.pathname!=='/'}catch{return false}
}
const failure=()=>new Error('Exact retained original selection unavailable; reopen the reviewed native source.');
const assert:(v:unknown)=>asserts v=v=>{if(!v)throw failure()};
/**
 * Internal receipt supplied only by the future reviewed native owner RPC.
 * The URI is an immutable/disposable verified *display copy*; never the
 * authoritative library unit path. documentVersion is bound by the extension
 * when it first opens that exact document. Receipt is not an execution grant.
 */
export interface NativeOriginalDisplayWitness{
 readonly displayUri:string;readonly documentVersion:number;
 readonly referenceId:string;readonly unitId:string;readonly unitRevision:bigint;
 readonly attachmentId:string;readonly attachmentVersion:bigint;readonly originalSha256:string;
 readonly originalByteLength:number;readonly utf8BomBytes:0|3;
 readonly mediaType:'text/plain'|'text/markdown'|'text/x-markdown';
}
export interface NativeEditorSelectionSnapshot{
 readonly uri:string;readonly version:number;readonly dirty:boolean;readonly closed:boolean;
 readonly text:string;readonly ranges:readonly {readonly startUtf16:number;readonly endUtf16:number}[];
}
export interface ExactNativeClaimSelection{
 readonly referenceId:string;readonly source:MessageInitShape<typeof NativeResidentClaimSourceSchema>;readonly selectedQuote:string;
}
function splitScalar(s:string,index:number){
 if(index<=0||index>=s.length)return false;const a=s.charCodeAt(index-1),b=s.charCodeAt(index);
 return a>=0xd800&&a<=0xdbff&&b>=0xdc00&&b<=0xdfff;
}
/**
 * Proves the whole editor buffer matches the original digest/length and uses
 * exact native UTF-16 selection positions, not substring search. An explicit
 * verified UTF-8 BOM may be omitted by VS Code's text decoder; account for
 * those 3 bytes only when the full digest matches. No newline normalization,
 * lossy re-encoding, repeated-text guess, or tolerance for dirty documents.
 * The actual backend must still reread the original and validate the actor
 * scope, association, reference, attachment version/digest and quote.
 */
export function deriveOriginalUtf8Selection(w:NativeOriginalDisplayWitness,doc:NativeEditorSelectionSnapshot):ExactNativeClaimSelection{
 assert(localFileUri(w.displayUri)&&doc.uri===w.displayUri&&Number.isSafeInteger(w.documentVersion)&&w.documentVersion>0&&doc.version===w.documentVersion&&!doc.dirty&&!doc.closed);
 assert(id(w.referenceId)&&id(w.unitId)&&u64(w.unitRevision)&&id(w.attachmentId)&&u64(w.attachmentVersion)&&sha(w.originalSha256)&&Number.isSafeInteger(w.originalByteLength)&&w.originalByteLength>0&&w.originalByteLength<=MAX_EDITOR_BYTES&&[0,3].includes(w.utf8BomBytes)&&['text/plain','text/markdown','text/x-markdown'].includes(w.mediaType));
 assert(doc.ranges.length===1&&typeof doc.text==='string'&&doc.text.length<=MAX_EDITOR_BYTES&&!/[\uD800-\uDFFF]/u.test(doc.text));
 const {startUtf16:start,endUtf16:end}=doc.ranges[0];assert(Number.isSafeInteger(start)&&Number.isSafeInteger(end)&&start>=0&&end>start&&end<=doc.text.length&&!splitScalar(doc.text,start)&&!splitScalar(doc.text,end));
 const encodedLength=Buffer.byteLength(doc.text,'utf8');assert(encodedLength<=MAX_EDITOR_BYTES);
 const buffer=Buffer.from(doc.text,'utf8');let prefix=0;
 if(buffer.byteLength!==w.originalByteLength||digest(buffer)!==w.originalSha256){
  const bom=Buffer.from([0xef,0xbb,0xbf]);
  assert(w.utf8BomBytes===3&&buffer.byteLength+3===w.originalByteLength&&createHash('sha256').update(bom).update(buffer).digest('hex')===w.originalSha256);prefix=3;
 }else assert((w.utf8BomBytes===3)===buffer.subarray(0,3).equals(Buffer.from([0xef,0xbb,0xbf])));
 const selectedQuote=doc.text.slice(start,end);const length=Buffer.byteLength(selectedQuote,'utf8');
 assert(!!selectedQuote.trim()&&length>0&&length<=MAX_QUOTE_BYTES&&!/[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f-\u009f]/u.test(selectedQuote));
 const offset=prefix+Buffer.byteLength(doc.text.slice(0,start),'utf8');
 assert(offset+length<=w.originalByteLength);
 return {referenceId:w.referenceId,source:{unitId:w.unitId,unitRevision:w.unitRevision,attachmentId:w.attachmentId,attachmentVersion:w.attachmentVersion,attachmentSha256:w.originalSha256,locator:{case:'plaintext',value:{byteOffset:BigInt(offset),byteLength:length}}},selectedQuote};
}
/** Actual native TextEditor adapter, synchronous snapshot. Do not call on
 * a WebView message or on selection-change events; only an explicit trusted
 * editor command with the held owner receipt and active editor. */
export function captureNativeOriginalEditor(w:NativeOriginalDisplayWitness,editor:Pick<TextEditor,'document'|'selections'>):ExactNativeClaimSelection{
 const doc=editor.document;assert(!doc.isClosed&&!doc.isDirty&&doc.uri.scheme==='file'&&doc.uri.authority===''&&doc.uri.toString()===w.displayUri&&doc.version===w.documentVersion&&editor.selections.length===1);
 assert(doc.lineCount>0&&doc.lineCount<=MAX_EDITOR_BYTES&&doc.offsetAt(doc.lineAt(doc.lineCount-1).range.end)<=MAX_EDITOR_BYTES);
 const selection=editor.selections[0];const text=doc.getText(),startUtf16=doc.offsetAt(selection.start),endUtf16=doc.offsetAt(selection.end);
 return deriveOriginalUtf8Selection(w,{uri:doc.uri.toString(),version:doc.version,dirty:doc.isDirty,closed:doc.isClosed,text,ranges:[{startUtf16,endUtf16}]});
}
