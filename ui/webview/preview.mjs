// Ordinary developer preview always launches the reviewed Angular/backend
// bridge, never the legacy isolated static renderer. No shell or fallback.
import { spawn } from 'node:child_process';
import { lstat, readFile, realpath } from 'node:fs/promises';
import { fileURLToPath } from 'node:url';
import path from 'node:path';

const ownFile=fileURLToPath(import.meta.url);
const app=path.resolve(path.dirname(ownFile),'../../app/browser-preview');
const fail=()=>Error('需指定真实 litshopd 和隔离开发库，并使用本地预览端口。');
const portNumber=raw=>{
  if(typeof raw!=='string'||!(/^[1-9][0-9]{0,4}$/).test(raw)||Number(raw)>65535)throw fail();
  return Number(raw);
};

async function plain(p,kind){
  if(typeof p!=='string'||!path.isAbsolute(p)||p!==path.resolve(p)||p!==await realpath(p))throw fail();
  const s=await lstat(p);if(s.isSymbolicLink()||(kind==='directory'?!s.isDirectory():!s.isFile()))throw fail();
  return s;
}
export async function preparePreviewLaunch(args,env){
  let cliHost,cliPort,strict=false;
  for(let i=0;i<args.length;i++){
    if(args[i]==='--host'&&cliHost===undefined&&i+1<args.length)cliHost=args[++i];
    else if(args[i]==='--port'&&cliPort===undefined&&i+1<args.length)cliPort=portNumber(args[++i]);
    else if(args[i]==='--strictPort'&&!strict)strict=true;
    else throw fail();
  }
  if((cliHost!==undefined&&cliHost!=='127.0.0.1')||(env.HOST!==undefined&&env.HOST!=='127.0.0.1')|| (env.LITSHOP_PREVIEW_ANGULAR!==undefined&&env.LITSHOP_PREVIEW_ANGULAR!=='1'))throw fail();
  const envPort=env.PORT===undefined?undefined:portNumber(env.PORT);
  if(cliPort!==undefined&&envPort!==undefined&&cliPort!==envPort)throw fail();
  const port=cliPort??envPort??4174;
  const daemon=env.LITSHOP_PREVIEW_DAEMON,root=env.LITSHOP_PREVIEW_ROOT;
  await plain(daemon,'file');await plain(root,'directory');
  const marker=path.join(root,'.litshop-preview.json'),stat=await plain(marker,'file');
  if(stat.size>1024)throw fail();
  const markerValue=JSON.parse(await readFile(marker,'utf8'));
  if(!markerValue||Object.keys(markerValue).length!==2||markerValue.version!==1||markerValue.purpose!=='litshop-dev-preview')throw fail();
  await plain(path.join(root,'library'),'directory');
  // Actual app's openPreview independently rechecks canonical scope, marker,
  // backend capability, private origin, complete Angular closure and RPC.
  return {cwd:app,buildArgs:[path.join(app,'build.mjs')],serverArgs:[path.join(app,'dist/server.cjs'),'--host','127.0.0.1','--port',String(port),'--strictPort'],
    env:{...env,HOST:'127.0.0.1',PORT:String(port),LITSHOP_PREVIEW_ANGULAR:'1'}};
}

async function run(args,env){
  const launch=await preparePreviewLaunch(args,env);
  let current,stopped=false;
  const stop=()=>{
    stopped=true;
    current?.kill('SIGTERM');
  };
  process.once('SIGTERM',stop);process.once('SIGINT',stop);
  const execute=argv=>new Promise((resolve,reject)=>{
    current=spawn(process.execPath,argv,{cwd:launch.cwd,env:launch.env,stdio:'inherit'});
    current.once('error',reject);
    current.once('exit',(status,signal)=>{current=undefined;resolve(signal?1:status??1);});
  });
  try{
    const built=await execute(launch.buildArgs);
    if(stopped||built!==0)return built||1;
    return await execute(launch.serverArgs);
  }finally{process.removeListener('SIGTERM',stop);process.removeListener('SIGINT',stop);}
}

if(process.argv[1]&&path.resolve(process.argv[1])===ownFile){
  try{process.exitCode=await run(process.argv.slice(2),process.env);}
  catch{console.error('Litshop 预览未启动：请设置 LITSHOP_PREVIEW_DAEMON、LITSHOP_PREVIEW_ROOT（含 .litshop-preview.json 的隔离开发库），并使用 127.0.0.1 与有效端口。不会回退到旧展示页面。');process.exitCode=1;}
}
