// Private native source picker projection. It accepts only the current
// daemon-issued scope/actor/reference and exact one-use selection witness.
import {create,toBinary} from '@bufbuild/protobuf';
import path from 'node:path';
import {NativeResidentOriginalScopeSchema,NativeResidentOriginalChoiceSchema,NativeResidentOriginalKind as K,type NativeResidentOriginalScope,type NativeResidentOriginalList,type NativeResidentOriginalListRequest,type NativeResidentOriginalOpenRequest,type NativeResidentOriginalDisplay,type NativeResidentView} from '../../../crates/litshop-rpc/proto/generated/ts/litshop/application/v1/application_pb';
import {residentActorScope} from './native_resident_model';
import {RpcProblem} from './rpc';
const demand:(v:unknown)=>asserts v=v=>{if(!v)throw new RpcProblem('Native original source receipt changed')};
const id=(v:unknown)=>typeof v==='string'&&/^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/.test(v)&&v!=='00000000-0000-0000-0000-000000000000';
const sha=(v:unknown)=>typeof v==='string'&&/^[a-f0-9]{64}$/.test(v);
const same=(a:Uint8Array,b:Uint8Array)=>Buffer.from(a).equals(Buffer.from(b));
const sameSource=(a:NativeResidentOriginalScope|undefined,b:NativeResidentOriginalScope|undefined)=>!!a&&!!b&&same(toBinary(NativeResidentOriginalScopeSchema,a),toBinary(NativeResidentOriginalScopeSchema,b));
const name=(v:string)=>!!v.trim()&&Buffer.byteLength(v)<=256&&!/[\u0000-\u001f\u007f-\u009f\uD800-\uDFFF/\\:]/u.test(v)&&v!=='.'&&v!=='..';
export function originalListRequest(view:NativeResidentView,referenceId:string,offset:number,limit=16):{scope:NativeResidentOriginalScope;request:NativeResidentOriginalListRequest;unitId:string;unitRevision:bigint}{
 const actor=residentActorScope(view),reference=view.live?.references.find(r=>r.referenceId===referenceId);
 demand(actor&&view.scope&&reference?.manifestSha256&&sha(reference.manifestSha256)&&Number.isInteger(offset)&&offset>=0&&offset<=4096&&Number.isInteger(limit)&&limit>=1&&limit<=16);
 const scope=create(NativeResidentOriginalScopeSchema,{scope:view.scope,actor,referenceId,manifestSha256:reference.manifestSha256});
 return {scope,request:{$typeName:'litshop.application.v1.NativeResidentOriginalListRequest',source:scope,offset,limit},unitId:reference.unitId,unitRevision:reference.unitRevision};
}
export function validateOriginalList(v:NativeResidentOriginalList,req:NativeResidentOriginalListRequest,unitId:string,unitRevision:bigint){
 demand(sameSource(v.source,req.source)&&id(v.listId)&&v.unitId===unitId&&v.unitRevision===unitRevision&&v.offset===req.offset&&v.total<=4096&&v.offset<=v.total&&v.choices.length===Math.min(req.limit,v.total-v.offset));
 const end=v.offset+v.choices.length;demand(v.nextOffset===(end<v.total?end:undefined)&&new Set(v.choices.map(c=>c.selectionId)).size===v.choices.length&&new Set(v.choices.map(c=>c.attachmentId)).size===v.choices.length);
 for(const c of v.choices)demand(id(c.selectionId)&&id(c.attachmentId)&&c.attachmentVersion>0n&&sha(c.attachmentSha256)&&c.byteLength>0n&&c.byteLength<=16777216n&&name(c.displayName)&&[K.PLAINTEXT,K.MARKDOWN].includes(c.kind));
 return v;
}
export function validateOriginalDisplay(v:NativeResidentOriginalDisplay,req:NativeResidentOriginalOpenRequest,list:NativeResidentOriginalList,configRoot:string){
 const choice=list.choices.find(c=>c.selectionId===req.selectionId);demand(choice&&v.choice&&same(toBinary(NativeResidentOriginalChoiceSchema,choice),toBinary(NativeResidentOriginalChoiceSchema,v.choice))&&sameSource(v.source,req.source)&&v.listId===list.listId&&v.listId===req.listId&&v.selectionId===req.selectionId&&v.unitId===list.unitId&&v.unitRevision===list.unitRevision&&id(v.displayReceiptId)&&[0,3].includes(v.utf8BomBytes)&&BigInt(v.utf8BomBytes)<=choice.byteLength);
 // Only the daemon-owned disposable copy in the already reviewed config
 // root may reach vscode.openTextDocument. No caller path is accepted.
 const parts=path.relative(configRoot,v.displayFile).split(path.sep);
 demand(typeof v.displayFile==='string'&&path.isAbsolute(v.displayFile)&&path.normalize(v.displayFile)===v.displayFile&&Buffer.byteLength(v.displayFile)<=4096&&!/[\u0000-\u001f\u007f-\u009f\uD800-\uDFFF]/u.test(v.displayFile)&&parts.length===2&&/^resident-display-[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/.test(parts[0])&&parts[1]===(choice.kind===K.MARKDOWN?'source.md':'source.txt'));
 return v;
}
