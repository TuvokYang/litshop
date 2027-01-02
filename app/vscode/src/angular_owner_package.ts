import * as vscode from 'vscode';
import {angularOwnerWebviewHtml,type AngularOwnerKind} from './webview_security';

/** A missing per-owner marker is a migration build without that owner.
 * An opted-in, malformed or incomplete bundle MUST NOT silently fall back.
 * Asynchronous reads are fenced by the original owner's generation. */
export async function installAngularOwner(view:vscode.Webview,root:vscode.Uri,owner:AngularOwnerKind,locale:'zh-CN'|'en-US',current:()=>boolean){
 const folder=vscode.Uri.joinPath(root,'angular-'+owner),marker=vscode.Uri.joinPath(folder,'owner.json');
 let bytes:Uint8Array;
 try{bytes=await vscode.workspace.fs.readFile(marker);}catch(error){
  if(error instanceof vscode.FileSystemError&&error.code==='FileNotFound')return current()?'absent':'retired';
  throw error;
 }
 if(!current())return 'retired';
 if(new TextDecoder('utf-8',{fatal:true}).decode(bytes)!==JSON.stringify({version:1,owner}))throw Error('Unexpected Angular owner package');
 for(const file of ['main.js','styles.css']){
  const stat=await vscode.workspace.fs.stat(vscode.Uri.joinPath(folder,file));
  if(stat.type!==vscode.FileType.File||stat.size<=0||stat.size>1024*1024)throw Error('Missing Angular owner asset');
 }
 if(!current())return 'retired';
 const asset=(file:string)=>view.asWebviewUri(vscode.Uri.joinPath(folder,file)).toString();
 view.options={...view.options,enableScripts:true,enableCommandUris:false,localResourceRoots:[folder]};
 view.html=angularOwnerWebviewHtml({owner,cspSource:view.cspSource,locale,scriptUri:asset('main.js'),styleUri:asset('styles.css')});
 return 'installed';
}
