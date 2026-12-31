import test from 'node:test';import assert from 'node:assert/strict';import {createHash} from 'node:crypto';
import {captureNativeOriginalEditor,deriveOriginalUtf8Selection,type NativeOriginalDisplayWitness,type NativeEditorSelectionSnapshot} from '../src/native_resident_selection';
const id=(n:number)=>'00000000-0000-4000-8000-'+String(n).padStart(12,'0'),uri='file:///tmp/litshop-private-display/fixture.md';
function fixture(text:string,raw=Buffer.from(text,'utf8'),bom:0|3=0):NativeOriginalDisplayWitness{
 return {displayUri:uri,documentVersion:1,referenceId:id(1),unitId:id(2),unitRevision:3n,attachmentId:id(4),attachmentVersion:5n,originalSha256:createHash('sha256').update(raw).digest('hex'),originalByteLength:raw.length,utf8BomBytes:bom,mediaType:'text/markdown'};
}
function select(text:string,startUtf16:number,endUtf16:number):NativeEditorSelectionSnapshot{return {uri,version:1,dirty:false,closed:false,text,ranges:[{startUtf16,endUtf16}]}}
test('native original UTF16 offsets identify the exact second Unicode/Markdown selection, not a search hit',()=>{
 const quote='中**文**😃',text='标题\r\n'+quote+'\r\n重复\r\n'+quote+'\r\n末尾',start=text.lastIndexOf(quote),doc=select(text,start,start+quote.length),w=fixture(text);
 const receipt=deriveOriginalUtf8Selection(w,doc);assert.equal(receipt.selectedQuote,quote);assert.equal(receipt.referenceId,w.referenceId);assert.equal(receipt.source.attachmentSha256,w.originalSha256);
 assert(receipt.source.locator?.case==='plaintext');assert.equal(receipt.source.locator.value.byteOffset,BigInt(Buffer.byteLength(text.slice(0,start))));assert.equal(receipt.source.locator.value.byteLength,Buffer.byteLength(quote));
 assert(!('displayUri' in receipt.source));assert(!JSON.stringify({quote:receipt.selectedQuote}).includes(uri));
});
test('verified UTF8 BOM stripped by editor is counted; literal BOM retained is counted once',()=>{
 const text='首行\r\n🌉结果',quote='🌉结果',start=text.indexOf(quote),raw=Buffer.concat([Buffer.from([0xef,0xbb,0xbf]),Buffer.from(text)]);
 const w=fixture(text,raw,3),a=deriveOriginalUtf8Selection(w,select(text,start,text.length));
 assert(a.source.locator?.case==='plaintext');assert.equal(a.source.locator.value.byteOffset,3n+BigInt(Buffer.byteLength(text.slice(0,start))));
 const retained='\ufeff'+text,b=deriveOriginalUtf8Selection(w,select(retained,start+1,retained.length));assert.deepEqual(b,a);
 assert.throws(()=>deriveOriginalUtf8Selection({...w,utf8BomBytes:0},select(text,start,text.length)));assert.throws(()=>deriveOriginalUtf8Selection({...w,utf8BomBytes:0},select(retained,start+1,retained.length)));
});
test('stale/dirty/changed URI/encoding or selection, surrogate split and newline normalization fail closed',()=>{
 const text='a\r\n😃重复',w=fixture(text),start=text.indexOf('😃'),doc=select(text,start,text.length);
 for(const bad of [{...doc,version:2},{...doc,dirty:true},{...doc,closed:true},{...doc,uri:'file:///tmp/other.md'},{...doc,uri:'vscode-remote://remote/fixture.md'},{...doc,text:text.replace('\r\n','\n'),ranges:[{startUtf16:start-1,endUtf16:text.length-1}]},{...doc,ranges:[{startUtf16:start+1,endUtf16:text.length}]},{...doc,ranges:[{startUtf16:start,endUtf16:start+1}]},{...doc,ranges:[...doc.ranges,...doc.ranges]},{...doc,ranges:[]},{...doc,ranges:[{startUtf16:start,endUtf16:start}]},{...doc,text:'a\ud800'}])assert.throws(()=>deriveOriginalUtf8Selection(w,bad));
 assert.throws(()=>deriveOriginalUtf8Selection({...w,originalSha256:'b'.repeat(64)},doc));const big='中'.repeat(6000);assert.throws(()=>deriveOriginalUtf8Selection(fixture(big),select(big,0,big.length)));
});

test('native adapter checks exact URI and held editor version before capturing text',()=>{
 const text='原件😃',w=fixture(text);let reads=0;
 const editor={document:{uri:{scheme:'file',authority:'',toString:()=>uri},isClosed:false,isDirty:false,version:1,lineCount:1,lineAt:()=>({range:{end:text.length}}),getText:()=>{reads++;return text},offsetAt:(position:number)=>position},selections:[{start:2,end:text.length}]} as unknown as Parameters<typeof captureNativeOriginalEditor>[1];
 const selection=captureNativeOriginalEditor(w,editor);assert.equal(selection.selectedQuote,'😃');assert.equal(reads,1);
 assert.throws(()=>captureNativeOriginalEditor({...w,displayUri:'file:///tmp/unissued.md'},editor));assert.equal(reads,1);
 assert.throws(()=>captureNativeOriginalEditor({...w,documentVersion:2},editor));assert.equal(reads,1);
});
