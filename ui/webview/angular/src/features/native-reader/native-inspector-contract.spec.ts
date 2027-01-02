import { describe, expect, it } from 'vitest';
import { decodeNativeReaderReply } from './native-reader-contract';
import { decodeNativeLiteratureInspector } from './native-inspector-contract';
import { decodeLibraryHostMessage,type LibrarySnapshot } from '../../../../src/library-contracts.js';
const id='aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa';
const owner='bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb';
const handle='cccccccc-cccc-4ccc-8ccc-cccccccccccc';
const item={id,title:'Paper',revision:'5'};
const base:LibrarySnapshot={viewRevision:2,locale:'zh-CN',mode:'detail',items:[],selectedItemId:id,
 detail:{summary:item,creators:[],attachments:1,notes:2,annotations:0},canSelect:false,canSearch:false,hasMore:false,canReviewMetadata:false};
const saved={itemId:id,itemRevision:'5',viewRevision:2,summary:{rows:[{selection:'原文',source:'Paper.pdf',sourceVersion:'1',messages:[{role:'assistant',text:'实际总结',createdAtMs:'1'}],partial:false}],partial:false},
 dialogue:{rows:[],partial:false},notes:{rows:[{text:'笔记',partial:false}],partial:false}};
const reader={owner,viewRevision:3,itemId:id,itemRevision:'5',choices:[{handle,title:'Paper.pdf',kind:'pdf'}],truncated:false};
const wrapped=(inspector:unknown,affordance:unknown=reader)=>({version:1,type:'library.snapshot',snapshot:{...base,nativeReader:affordance,nativeInspector:inspector}});
describe('private native saved inspector',()=>{
 it('matches exact selection, strips all content from ordinary metadata payload',()=>{
  expect(decodeLibraryHostMessage(wrapped(saved))).toBeUndefined();
  const decoded=decodeNativeReaderReply(wrapped(saved),item,false)!;
  expect(decoded.metadata.snapshot).not.toHaveProperty('nativeInspector');
  expect(decoded.reader?.inspector?.summary.rows[0]?.messages[0]?.text).toBe('实际总结');
  expect(decodeNativeReaderReply(wrapped(saved,null),item,false)?.reader).toBeUndefined();
 });
 it('rejects malformed, stale, path-bearing or oversized data',()=>{
  for(const wrong of [{...saved,itemId:owner},{...saved,itemRevision:'4'},{...saved,viewRevision:3},{...saved,summary:{...saved.summary,path:'/secret'}},
   {...saved,summary:{partial:false,rows:[{...saved.summary.rows[0],source:'/secret'}]}},
   {...saved,notes:{rows:[{text:'长'.repeat(16384),partial:false}],partial:false}}]){
   expect(decodeNativeLiteratureInspector(wrong,base)).toBeUndefined();
   expect(decodeNativeReaderReply(wrapped(wrong),item,false)?.reader?.inspector).toBeUndefined();
  }
 });
});
