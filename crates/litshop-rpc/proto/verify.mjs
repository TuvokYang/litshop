// Optional cross-language integration test against a real isolated litshopd.
// Input arguments are owner-created temporary fixture paths, never real user data.
import { spawn } from "node:child_process";
import { once } from "node:events";
import assert from "node:assert/strict";
import { create, toBinary, fromBinary } from "@bufbuild/protobuf";
import { FrameSchema, PreviewAvailability, DocumentKind } from "./generated/ts/litshop/application/v1/application_pb.ts";
const [daemon,library,research]=process.argv.slice(2);
assert(daemon&&library&&research);
const p=spawn(daemon,["--library",library,"--research-base",research],{env:{SYSTEMROOT:process.env.SYSTEMROOT||""},stdio:["pipe","pipe","ignore"],windowsHide:true});
const exited=once(p,"exit");const deadline=setTimeout(()=>p.kill(),15000);deadline.unref();
const stream=p.stdout[Symbol.asyncIterator]();let buffered=Buffer.alloc(0);
async function read(){
  while(buffered.length<4){const n=await stream.next();assert(!n.done,"premature EOF");buffered=Buffer.concat([buffered,n.value]);}
  const size=buffered.readUInt32BE(0);assert(size>0&&size<=512*1024);
  while(buffered.length<4+size){const n=await stream.next();assert(!n.done,"incomplete frame");buffered=Buffer.concat([buffered,n.value]);}
  const frame=fromBinary(FrameSchema,buffered.subarray(4,4+size));buffered=buffered.subarray(4+size);return frame.direction;
}
async function send(direction){
  const bytes=toBinary(FrameSchema,create(FrameSchema,{direction})),len=Buffer.alloc(4);
  assert(bytes.length>0&&bytes.length<=512*1024);len.writeUInt32BE(bytes.length);
  await new Promise((resolve,reject)=>p.stdin.write(Buffer.concat([len,bytes]),e=>e?reject(e):resolve()));
}
async function request(id,method){await send({case:"applicationRequest",value:{requestId:BigInt(id),method}});}
try{
  await request(1,{case:"initialize",value:{protocolVersion:1,clientName:"typescript-fixture",host:{previewCapability:true}}});
  const reverse=await read();assert.equal(reverse.case,"hostRequest");assert.equal(reverse.value.requestId,1n);
  assert.equal(reverse.value.method.case,"previewCapability");assert.equal(reverse.value.method.value.kind,DocumentKind.PDF);
  await send({case:"hostResponse",value:{requestId:1n,result:{case:"preview",value:{availability:PreviewAvailability.UNSUPPORTED}}}});
  const init=await read();assert.equal(init.case,"applicationResponse");assert.equal(init.value.requestId,1n);assert.equal(init.value.result.case,"capabilities");
  assert.equal(init.value.result.value.hostPdfPreview,PreviewAvailability.UNSUPPORTED);
  await request(2,{case:"listLibrary",value:{limit:64}});
  const list=await read();assert.equal(list.value.result.case,"itemPage");
  assert.equal(list.value.result.value.items.length,2);assert.equal(list.value.result.value.items[0].title,"Alpha visible evidence");
  await request(3,{case:"listResearch",value:{limit:8}});
  const studies=await read();assert.equal(studies.value.result.case,"researchPage");assert.equal(studies.value.result.value.projects[0].name,"Owner study");
  p.stdin.end();const [code]=await exited;assert.equal(code,0);
  console.log("PASS generated TypeScript binary Protobuf <-> actual Rust litshopd, reverse Host preview unsupported");
}finally{clearTimeout(deadline);if(p.exitCode===null)p.kill();}
