// Explicit test candidate only. Does not install tools/packages, start a
// server, launch the app, change system permissions or alter the default build.
import {spawnSync} from 'node:child_process';
import {createHash} from 'node:crypto';
import {closeSync,lstatSync,mkdirSync,mkdtempSync,openSync,readFileSync,readSync,realpathSync,writeFileSync} from 'node:fs';
import path from 'node:path';
import {fileURLToPath} from 'node:url';

const TARGET='x86_64-pc-windows-msvc';
const OWNERS=Object.freeze([
 {name:'workbench',configuration:'production,native-workbench-owner',header:'LITSHOP-WEBVIEW-ANGULAR-ASSETS-V1',slot:'WEBVIEW'},
 {name:'settings',configuration:'production,native-settings-window-owner',flag:'--settings',header:'LITSHOP-WEBVIEW-ANGULAR-SETTINGS-ASSETS-V1',slot:'SETTINGS'},
 {name:'archived-task',configuration:'production,native-archived-task-owner',flag:'--archived-task',header:'LITSHOP-WEBVIEW-ANGULAR-ARCHIVED-TASK-ASSETS-V1',slot:'ARCHIVED_TASK'},
 {name:'reader-assistant',configuration:'production,native-reader-assistant-owner',flag:'--reader-assistant',header:'LITSHOP-WEBVIEW-ANGULAR-READER-ASSISTANT-ASSETS-V1',slot:'READER_ASSISTANT'},
 {name:'add-agent',configuration:'production,native-add-agent-owner',flag:'--add-agent',header:'LITSHOP-WEBVIEW-ANGULAR-ADD-AGENT-ASSETS-V1',slot:'ADD_AGENT'},
]);
export const usage='Usage: node scripts/build-native-webview-candidate.mjs --prepare-only | --build [--debug | --release] [--artifact-test]\n'+
 '--prepare-only  Build the four private Angular owners and UTF-8 manifests; no Cargo.\n'+
 '--build         Also build their isolated Windows x64 MSVC test candidate (already prepared offline dependencies and SDK).\n'+
 '--artifact-test Explicitly include the debug-only native artifact acceptance feature; requires --build --debug.\n';
export function parseArgs(args){
 if(args.length===1&&args[0]==='--help')return {mode:'help'};
 let mode,profile,artifactTest=false;
 for(const arg of args){
  if(arg==='--prepare-only'||arg==='--build'){
   if(mode)throw Error('Choose exactly one mode');
   mode=arg.slice(2);
  }else if(arg==='--debug'||arg==='--release'){
   if(profile)throw Error('Choose exactly one build profile');
   profile=arg.slice(2);
  }else if(arg==='--artifact-test'){
   if(artifactTest)throw Error('Artifact test flag may be specified only once');
   artifactTest=true;
  }else throw Error('Unknown argument');
 }
 if(!mode)throw Error('An explicit mode is required');
 if(mode==='prepare-only'&&profile)throw Error('Prepare-only does not accept a Cargo profile');
 if(artifactTest&&(mode!=='build'||profile!=='debug'))throw Error('--artifact-test requires explicit --build --debug');
 return mode==='build'?{mode,profile:profile??'release',...(artifactTest?{artifactTest:true}:{})}:{mode};
}
export function validatePlatform(mode,platform,arch){
 if(mode==='build'&&(platform!=='win32'||arch!=='x64'))throw Error('Cargo candidate build requires native Windows x64 MSVC; use --prepare-only on this computer');
}
export function planCandidate(root,candidate,options,node=process.execPath){
 if(!path.isAbsolute(root)||!path.isAbsolute(candidate))throw Error('Use absolute checkout and candidate paths');
 if(options.artifactTest===true&&(options.mode!=='build'||options.profile!=='debug'))throw Error('--artifact-test requires explicit --build --debug');
 const features='litshop-gui/native-webview-host'+(options.artifactTest===true?',litshop-gui/native-artifact-owner-test':'');
 const angular=path.join(root,'ui','webview','angular'),cargoTarget=path.join(candidate,'cargo-target');
 const owners=OWNERS.map(v=>{
  const output=path.join(candidate,'owners',v.name),dist=path.join(output,'browser'),manifest=path.join(candidate,v.name+'.manifest');
  return {...v,output,dist,manifest,
   buildArgs:[path.join(angular,'node_modules','@angular','cli','bin','ng.js'),'build','--configuration',v.configuration,'--progress=false','--output-path',output],
   manifestArgs:[path.join(angular,'package-native-owner.mjs'),dist,...(v.flag?[v.flag]:[])]};
 });
 const env={};
 for(const owner of owners){
  env['LITSHOP_APPROVED_'+owner.slot+'_DIST']=owner.dist;
  env['LITSHOP_APPROVED_'+owner.slot+'_MANIFEST']=owner.manifest;
 }
 return {root,candidate,angular,node,owners,env,prepareArgs:[path.join(angular,'prepare-assets.mjs')],
  ...(options.mode==='build'?{
   cargoTarget,features,profileDir:path.join(cargoTarget,TARGET,options.profile),
   cargoArgs:['build','--locked','--offline','--target',TARGET,'--target-dir',cargoTarget,'-p','litshop','-p','litshop-gui','--features',features,...(options.profile==='release'?['--release']:[])],
   checker:path.join(candidate,'verify-pe.exe'),
  }:{}),
 };
}
export function cargoEnvironment(ambient,plan){
 return {...ambient,...plan.env,...(plan.cargoTarget?{CARGO_TARGET_DIR:plan.cargoTarget}:{}),CARGO_NET_OFFLINE:'true',LIT_NATIVE_RUNTIME_OFFLINE:'1'};
}
function canonicalDirectory(p){
 const stat=lstatSync(p);
 if(!stat.isDirectory()||stat.isSymbolicLink()||realpathSync(p)!==p)throw Error('Expected an ordinary canonical directory: '+p);
 return p;
}
function regularFile(p){
 const stat=lstatSync(p);
 if(!stat.isFile()||stat.isSymbolicLink()||!stat.size)throw Error('Expected an ordinary non-empty file: '+p);
}
function fileSha(p){
 regularFile(p);
 const fd=openSync(p,'r'),hash=createHash('sha256'),buffer=Buffer.allocUnsafe(64*1024);
 try{for(;;){const n=readSync(fd,buffer,0,buffer.length,null);if(n===0)break;hash.update(buffer.subarray(0,n));}}
 finally{closeSync(fd);}
 return hash.digest('hex');
}
function readJson(p){return JSON.parse(readFileSync(p,'utf8'));}
/** Verify direct frontend dependencies against the reviewed lock. This does
 * not install packages or attest all transitive installed files; the operator
 * must already have installed the exact lock with scripts disabled. */
export function checkDirectDependencies(angular){
 const pkg=readJson(path.join(angular,'package.json')),lock=readJson(path.join(angular,'package-lock.json'));
 const groups=['dependencies','devDependencies'];
 for(const group of groups){
  const wanted=pkg[group]??{},locked=lock.packages?.['']?.[group]??{};
  if(Object.keys(wanted).length!==Object.keys(locked).length)throw Error('Frontend package and lock differ');
  for(const [name,version] of Object.entries(wanted)){
   if(locked[name]!==version||lock.packages?.['node_modules/'+name]?.version!==version)throw Error('Frontend package and lock differ: '+name);
   let installed;try{installed=readJson(path.join(angular,'node_modules',name,'package.json'));}
   catch{throw Error('Missing locked frontend dependency: '+name+'; prepare the reviewed lock separately');}
   if(installed.version!==version)throw Error('Installed frontend dependency differs from lock: '+name);
  }
 }
}
function successful(result,label){
 if(result.error||result.status!==0)throw Error(label+' failed'+(result.error?' ('+result.error.code+')':result.signal?' ('+result.signal+')':' (exit '+String(result.status)+')'));
}
function capture(exe,args,cwd,env,label){
 const result=spawnSync(exe,args,{cwd,env,encoding:'utf8',shell:false,windowsHide:true,maxBuffer:128*1024});
 successful(result,label);return result.stdout;
}
export function reviewedRuntimeCache(root,ambient){
 if((ambient.LIT_NATIVE_RUNTIME_SKIP??'0')!=='0'||ambient.LIT_PDFIUM_PATH!==undefined||ambient.LIT_MPV_PATH!==undefined)
  throw Error('Remove native-runtime developer skip/local overrides before making a pinned test candidate');
 const archives=['pdfium-win-x64-8179.tgz','libmpv-v0.42.0-x86_64-w64-mingw32-lgpl.zip'];
 const provided=ambient.LIT_NATIVE_RUNTIME_CACHE;
 if(provided!==undefined&&!path.isAbsolute(provided))throw Error('LIT_NATIVE_RUNTIME_CACHE must be absolute');
 const candidates=provided!==undefined?[path.resolve(provided)]:[path.join(root,'target',TARGET,'.litshop-native-cache'),path.join(root,'target','.litshop-native-cache')];
 for(const p of candidates){
  try{const cache=canonicalDirectory(p);for(const name of archives)regularFile(path.join(cache,name));return cache;}
  catch{if(provided!==undefined)break;}
 }
 throw Error('Both pinned offline runtime archives must already exist in LIT_NATIVE_RUNTIME_CACHE (absolute path); no archives were fetched');
}
function preflightWindows(root,env){
 // Explicit existing MSVC/SDK developer prompt, never install or change PATH.
 for(const cmd of ['cl.exe','link.exe','lib.exe','fxc.exe'])capture('where.exe',[cmd],root,env,'Locate '+cmd);
 const host=capture('rustc',['-vV'],root,env,'Rust compiler');
 if(!host.split(/\r?\n/).includes('host: '+TARGET))throw Error('Expected native x64 MSVC Rust host');
 const libdir=capture('rustc',['--print','target-libdir','--target',TARGET],root,env,'Rust MSVC target').trim();
 try{if(!libdir||!lstatSync(libdir).isDirectory())throw Error('Missing MSVC target');}
 catch{throw Error('MSVC Rust target must already be installed');}
 capture('cargo',['--version'],root,env,'Cargo');
}
function logged(exe,args,cwd,env,log,label){
 console.log(label+' (log: '+log+')');
 const fd=openSync(log,'wx');
 try{successful(spawnSync(exe,args,{cwd,env,stdio:['ignore',fd,fd],shell:false,windowsHide:true}),label);}
 catch(error){throw Error(error.message+'; inspect '+log);}
 finally{closeSync(fd);}
}
function writeManifest(owner,node,cwd,env,log){
 // Spawn the repository's unchanged exact module-closure validator. Writing
 // native stdout bytes directly avoids PowerShell 5.1 UTF-16 redirection.
 const fd=openSync(log,'wx');
 let result;
 try{result=spawnSync(node,owner.manifestArgs,{cwd,env,shell:false,windowsHide:true,stdio:['ignore','pipe',fd],maxBuffer:64*1024});}
 finally{closeSync(fd);}
 try{successful(result,'Validate '+owner.name+' asset closure');}catch(error){throw Error(error.message+'; inspect '+log);}
 const b=result.stdout;
 if(!Buffer.isBuffer(b)||b.length>64*1024||!b.toString('utf8').startsWith(owner.header+'\n')||b.at(-1)!==10)throw Error('Invalid Angular owner manifest: '+owner.name);
 writeFileSync(owner.manifest,b,{flag:'wx'});
}
function main(args){
 const options=parseArgs(args);
 if(options.mode==='help'){console.log(usage);return;}
 validatePlatform(options.mode,process.platform,process.arch);
 const root=realpathSync(fileURLToPath(new URL('..',import.meta.url))),angular=path.join(root,'ui','webview','angular');
 checkDirectDependencies(angular);
 // In an approved checkout the normal Angular CLI uses existing local
 // package files only; production disables remote font optimisation.
 const env={...process.env,GOMAXPROCS:'2',NG_BUILD_MAX_WORKERS:'2',npm_config_update_notifier:'false'};
 const locks={cargo:fileSha(path.join(root,'Cargo.lock')),angular:fileSha(path.join(angular,'package-lock.json'))};
 if(options.mode==='build'){
  env.LIT_NATIVE_RUNTIME_CACHE=reviewedRuntimeCache(root,env);
  preflightWindows(root,cargoEnvironment(env,{env:{}}));
 }
 const target=path.join(root,'target');try{mkdirSync(target);}catch(error){if(error.code!=='EEXIST')throw error;}
 canonicalDirectory(target);
 const candidate=canonicalDirectory(mkdtempSync(path.join(target,'native-webview-candidate-')));
 const plan=planCandidate(root,candidate,options);
 console.log('Private candidate directory: '+candidate);
 logged(plan.node,plan.prepareArgs,angular,env,path.join(candidate,'prepare.log'),'Prepare repository icons');
 for(const owner of plan.owners){
  logged(plan.node,owner.buildArgs,angular,env,path.join(candidate,owner.name+'.build.log'),'Build '+owner.name+' (Angular AOT)');
  canonicalDirectory(owner.dist);
  writeManifest(owner,plan.node,angular,env,path.join(candidate,owner.name+'.manifest.log'));
 }
 const receipt={version:1,mode:options.mode,lockSha256:locks,node:process.version,owners:Object.fromEntries(plan.owners.map(v=>[v.name,{dist:v.dist,manifest:v.manifest,manifestSha256:fileSha(v.manifest)}]))};
 if(locks.cargo!==fileSha(path.join(root,'Cargo.lock'))||locks.angular!==fileSha(path.join(angular,'package-lock.json')))throw Error('Reviewed lock changed during preparation');
 // Preserve the six exact path variables as structured data for a later
 // reviewed operator step; never install/export them to the environment.
 writeFileSync(path.join(candidate,'approved-owner-inputs.json'),JSON.stringify({...receipt,environment:plan.env},null,2)+'\n',{flag:'wx'});
 if(options.mode==='prepare-only'){console.log('Prepared all four private owner manifests; no Cargo build or runtime launch.');return;}
 const buildEnv=cargoEnvironment(env,plan);
 logged('cargo',plan.cargoArgs,root,buildEnv,path.join(candidate,'cargo.log'),'Build explicit Windows native-WebView test candidate');
 logged('rustc',['--edition=2021','--target',TARGET,path.join(root,'scripts','windows-pe-subsystem.rs'),'-o',plan.checker],root,buildEnv,path.join(candidate,'pe-checker.log'),'Compile existing PE checker');
 logged(plan.checker,[plan.profileDir],root,buildEnv,path.join(candidate,'pe-verify.log'),'Verify actual CLI and GUI PE subsystems');
 if(locks.cargo!==fileSha(path.join(root,'Cargo.lock'))||locks.angular!==fileSha(path.join(angular,'package-lock.json')))throw Error('Reviewed lock changed during build');
 const binarySha256=Object.fromEntries(['litshop.exe','litshop-gui.exe'].map(name=>[name,fileSha(path.join(plan.profileDir,name))]));
 writeFileSync(path.join(candidate,'candidate-build.json'),JSON.stringify({...receipt,profile:options.profile,artifactTest:options.artifactTest===true,features:plan.features,target:TARGET,binaries:plan.profileDir,binarySha256},null,2)+'\n',{flag:'wx'});
 console.log('Built and PE-verified test binaries: '+plan.profileDir);
 if(options.artifactTest)console.log('Debug-only native artifact acceptance feature included; its actual physical behavior remains unverified.');
 console.log('Physical WebView2 acceptance still requires the dedicated offline Windows operator gate; no application was launched.');
}
if(process.argv[1]&&path.resolve(process.argv[1])===fileURLToPath(import.meta.url)){
 try{main(process.argv.slice(2));}catch(error){console.error('Native WebView candidate: '+error.message);process.exitCode=1;}
}
