import { spawnSync } from 'node:child_process';
import { cpSync, mkdirSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
const root=fileURLToPath(new URL('.',import.meta.url));
const compiler=process.env.TSC_JS??fileURLToPath(new URL('node_modules/typescript/lib/tsc.js',import.meta.url));
const r=spawnSync(process.execPath,[compiler,'-p','tsconfig.json'],{cwd:root,stdio:'inherit'});
if(r.status!==0)process.exit(r.status??1);
mkdirSync(new URL('dist/',import.meta.url),{recursive:true});
cpSync(new URL('static/',import.meta.url),new URL('dist/',import.meta.url),{recursive:true});
