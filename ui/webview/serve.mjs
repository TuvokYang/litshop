import { createServer } from 'node:http';
import { readFile } from 'node:fs/promises';
import { fileURLToPath } from 'node:url';
import path from 'node:path';
// Historical component-regression harness only. The ordinary preview uses
// preview.mjs and the real Angular/backend bridge. Port 4174 is reserved for
// ordinary operator inspection and must never serve these retired samples.
const port=Number(process.env.PORT);
if(process.env.LITSHOP_LEGACY_COMPONENT_TEST!=='1'||process.env.HOST!=='127.0.0.1'||!Number.isInteger(port)||port<1||port>65535||port===4174){
  console.error('Legacy component server is only available to explicit local historical tests on a non-preview port.');
  process.exit(1);
}
const root=fileURLToPath(new URL('./dist/',import.meta.url));
const types={'.html':'text/html; charset=utf-8','.js':'text/javascript; charset=utf-8','.css':'text/css; charset=utf-8','.svg':'image/svg+xml'};
const server=createServer(async(req,res)=>{
  const raw=new URL(req.url??'/', 'http://localhost').pathname;
  if(!['GET','HEAD'].includes(req.method??'')||!/^\/(?:[a-zA-Z0-9_-]+\/)*[a-zA-Z0-9_.-]*$/.test(raw)||raw.includes('..')){res.writeHead(404).end();return}
  const name=raw==='/'?'preview.html':raw.slice(1),target=path.join(root,name),type=types[path.extname(target)];
  if(!type){res.writeHead(404).end();return}
  try{const bytes=await readFile(target);res.writeHead(200,{'Content-Type':type,'Cache-Control':'no-store','X-Content-Type-Options':'nosniff'});res.end(req.method==='HEAD'?undefined:bytes)}catch{res.writeHead(404).end()}
});
server.listen(port,'127.0.0.1',()=>console.log('Historical Litshop component test server ready'));
