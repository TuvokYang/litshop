import { spawnSync } from 'node:child_process';
import { cpSync, mkdirSync, readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import path from 'node:path';
import {build} from 'esbuild';
const root=fileURLToPath(new URL('.',import.meta.url));
const compiler=process.env.TSC_JS??fileURLToPath(new URL('node_modules/typescript/lib/tsc.js',import.meta.url));
const args=process.argv.slice(2);
if(args.length&&(args.length!==2||args[0]!=='--outDir'||!path.isAbsolute(args[1])))throw Error('Expected an absolute local output directory');
const out=args[1]??path.join(root,'dist');
const r=spawnSync(process.execPath,[compiler,'-p','tsconfig.json','--outDir',out,'--noEmitOnError'],{cwd:root,stdio:'inherit'});
if(r.status!==0)process.exit(r.status??1);
mkdirSync(out,{recursive:true});
// Only the renderer's closed dependency graph is bundled. No CDN modules,
// dynamic imports or fonts. KaTeX emits native MathML; license notices remain
// in the distributed module, including parse5's entities dependency.
const licenses=['marked','katex','parse5','entities'].map(name=>name+'\n'+readFileSync(path.join(root,'node_modules',name,'LICENSE'),'utf8')).join('\n\n');
await build({absWorkingDir:root,entryPoints:['src/rich-content.ts'],outfile:path.join(out,'rich-content.js'),bundle:true,minify:true,platform:'browser',format:'esm',target:'es2022',legalComments:'inline',banner:{js:'/*! Bundled dependency licenses:\n'+licenses.replaceAll('*/','* /')+'\n*/'}});
cpSync(path.join(root,'static'),out,{recursive:true});
