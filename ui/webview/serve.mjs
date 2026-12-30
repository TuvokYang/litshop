import { createServer } from 'node:http';
import { readFile } from 'node:fs/promises';
import { fileURLToPath } from 'node:url';
import path from 'node:path';
const root=fileURLToPath(new URL('./dist/',import.meta.url));
const types={'.html':'text/html; charset=utf-8','.js':'text/javascript; charset=utf-8','.css':'text/css; charset=utf-8','.svg':'image/svg+xml'};
const server=createServer(async(req,res)=>{
  const raw=new URL(req.url??'/', 'http://localhost').pathname;
  if(!['GET','HEAD'].includes(req.method??'')||!/^\/(?:[a-zA-Z0-9_-]+\/)*[a-zA-Z0-9_.-]*$/.test(raw)||raw.includes('..')){res.writeHead(404).end();return}
  const name=raw==='/'?'preview.html':raw.slice(1),target=path.join(root,name),type=types[path.extname(target)];
  if(!type){res.writeHead(404).end();return}
  try{const bytes=await readFile(target);res.writeHead(200,{'Content-Type':type,'Cache-Control':'no-store','X-Content-Type-Options':'nosniff'});res.end(req.method==='HEAD'?undefined:bytes)}catch{res.writeHead(404).end()}
});
server.listen(Number(process.env.PORT??4174),process.env.HOST??'127.0.0.1',()=>console.log('Litshop shared components preview ready'));
