// Build only the actual wire-to-projection title acceptance entry for the
// Rust scheduler fixture. No legacy renderer, VSIX or Angular AOT build.
import fs from 'node:fs/promises';
import path from 'node:path';
import {fileURLToPath} from 'node:url';
import {build} from 'esbuild';

const here=path.dirname(fileURLToPath(import.meta.url)),root=path.dirname(here);
const args=process.argv.slice(2);
if(args.length>1||(args.length===1&&!path.isAbsolute(args[0])))throw Error('Expected one optional absolute output path');
const output=args[0]??path.join(root,'dist','permanent_title_actual.test.cjs');
if(!output.endsWith('.cjs'))throw Error('Expected CommonJS test output');
const bundle=await build({entryPoints:[path.join(here,'permanent_title_actual.test.ts')],absWorkingDir:root,
 outfile:output,bundle:true,write:false,metafile:true,platform:'node',target:'node20',format:'cjs',
 external:['vscode'],nodePaths:[path.join(root,'node_modules')]});
const inputs=Object.keys(bundle.metafile.inputs).map(s=>s.replaceAll('\\','/'));
if(!inputs.some(s=>s.endsWith('/ui/webview/src/board-projection.ts'))||
 inputs.some(s=>s.endsWith('/ui/webview/src/research-board-shell.ts')))
 throw Error('Actual title acceptance must use canonical board projection, never legacy renderer');
if(bundle.outputFiles.length!==1||bundle.outputFiles[0].path!==output)throw Error('Unexpected actual title test bundle path');
await fs.mkdir(path.dirname(output),{recursive:true});await fs.writeFile(output,bundle.outputFiles[0].contents);
console.log(output);
