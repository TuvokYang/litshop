// Trusted fixed entry inside the isolated stage only. The host never starts
// this program directly; it is NOT an isolation boundary.
"use strict";
const fs = require("node:fs");
const readline = require("node:readline");
const entry = require("node:path").join(__dirname, "artifact.cjs");
const rows = readline.createInterface({input:process.stdin, crlfDelay: Infinity})[Symbol.asyncIterator]();
const emit = o => {
  const data = JSON.stringify(o);
  if (Buffer.byteLength(data) > 32768) throw Error("oversize");
  fs.writeSync(1, data+"\n");
};
const next = async () => {
  const r=await rows.next();
  if (r.done || Buffer.byteLength(r.value)>32768) throw Error("invalid frame");
  return JSON.parse(r.value);
};
let seq = 1;
(async () => {
  const open = await next();
  if (open.op !== "run" || open.v !== 1) throw Error("bad hello");
  let pending = false;
  const ctx = Object.freeze({call:async (name,args)=>{
    if (pending) throw Error("concurrent calls unsupported");
    pending = true;
    try {
      const n=seq++;
      emit({op:"call",seq:n,name,args});
      const r=await next();
      if (r.op!=="result" || r.seq!==n) throw Error("invalid result");
      return r.data;
    } finally { pending=false; }
  }});
  const plugin = require(entry);
  const data = await plugin.run(open.input,ctx);
  if (pending || data === undefined) throw Error("incomplete result");
  emit({op:"done",seq,data});
})().catch(()=>{try{emit({op:"fail",seq});}catch{}process.exitCode=1;});
