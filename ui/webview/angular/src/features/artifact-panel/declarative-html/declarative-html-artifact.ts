// Pure local presentation adapter. Caller is the existing ArtifactPanelStore
// AFTER decodeOwnerArtifactDocument, exact scope/revision and Preview checks.
// No new renderer route or HTML injection; reuse the shared sealed projector.
import type {VerifiedArtifactDocument} from '../../../../../src/artifact-document.js';
import {isIssuedTree,projectRichFences,verifiedProjection,type RichProjection,type SafeTree} from '../../../shared/message-content/rich/rich-projection.js';

const HTML='http://www.w3.org/1999/xhtml';
const MAX_SOURCE_BYTES=64*1024;
const MAX_DISCLOSURES=32;
const encoder=new TextEncoder();
type HtmlProjection=Extract<RichProjection,{kind:'math'|'svg'|'html'}> & {readonly kind:'html'};

/** Accept the actual fragment, or a deliberately narrow complete document.
 * Validate ALL discarded wrapper text first. Never strip arbitrary head/body
 * markup, CSS, hidden attributes or scripts before the existing token-coverage
 * validator. Any unsupported wrapper stays in the already available inert
 * artifact preview. Prefix/suffix recognition is bounded separately from
 * document body, whose exact original markup is passed to the shared parser.
 */
function bodyFragment(source:string):string|undefined{
 if(source.length>MAX_SOURCE_BYTES||encoder.encode(source).length>MAX_SOURCE_BYTES||source.includes('\0'))return;
 const raw=source.trim();
 if(!/^(?:<!doctype\b|<html\b)/i.test(raw))return source;
 const head=raw.slice(0,2048),bodyStart=/<body>/i.exec(head);
 if(!bodyStart)return;
 const start=bodyStart.index+bodyStart[0].length;
 const prefix=raw.slice(0,start);
 // Restrict wrapper to harmless metadata. Deliberately no arbitrary meta,
 // title markup, base, stylesheet, style, scripts or body attributes.
 const safePrefix=/^(?:<!doctype html>[\t\r\n ]*)?<html(?: lang="[A-Za-z]{1,8}(?:-[A-Za-z0-9]{1,8}){0,4}")?>[\t\r\n ]*(?:<head>[\t\r\n ]*(?:<meta charset="utf-8"[\t ]*\/?>[\t\r\n ]*)?(?:<title>[^<>]{0,256}<\/title>[\t\r\n ]*)?<\/head>[\t\r\n ]*)?<body>$/i;
 if(!safePrefix.test(prefix))return;
 const tail=raw.slice(-512),endTag=/<\/body>[\t\r\n ]*<\/html>$/i.exec(tail);
 if(!endTag)return;
 const end=raw.length-tail.length+endTag.index;
 if(end<start)return;
 return raw.slice(start,end);
}

const summaryInline=new Set(['span','strong','b','em','i','del','s','u','mark','small','sub','sup','code','kbd','samp']);
function summaryText(node:SafeTree):string|undefined{
 let text='';
 for(const child of node.children){
  if(typeof child==='string'){text+=child;continue;}
  if(child.namespace!==HTML||!summaryInline.has(child.tag))return;
  const segment=summaryText(child);if(segment===undefined)return;text+=segment;
 }
 return text;
}
function disclosureCount(root:SafeTree):number|undefined{
 if(!isIssuedTree(root))return;
 let count=0;
 const visit=(node:SafeTree,parent:SafeTree|undefined):boolean=>{
  if(node.namespace===HTML&&node.tag==='summary'&&
    (parent?.namespace!==HTML||parent.tag!=='details'))return false;
  if(node.namespace===HTML&&node.tag==='details'){
   if(++count>MAX_DISCLOSURES)return false;
   const visible=node.children.filter(child=>typeof child!=='string'||child.trim());
   const first=visible[0];
   if(!first||typeof first==='string'||first.namespace!==HTML||first.tag!=='summary'||!summaryText(first)?.trim())return false;
   if(visible.filter(child=>typeof child!=='string'&&child.namespace===HTML&&child.tag==='summary').length!==1)return false;
  }
  return node.children.every(child=>typeof child==='string'||visit(child,node));
 };
 return visit(root,undefined)&&count>0?count:undefined;
}

/** Pure bounded subset parser. An issued result is a genuine existing sealed
 * projection, not arbitrary source HTML and not execution authorization.
 * This function is exported for exact focused parser tests and the owner
 * adapter below; never use it as a new admission mechanism.
 */
export function projectDeclarativeDisclosureSource(source:string):HtmlProjection|undefined{
 const fragment=bodyFragment(source);if(fragment===undefined)return;
 const p=projectRichFences([{language:'html',source:fragment}])[0];
 return p?.kind==='html'&&disclosureCount(p.tree)!==undefined?p as HtmlProjection:undefined;
}
export function verifiedDeclarativeDisclosure(p:RichProjection):HtmlProjection|undefined{
 const verified=verifiedProjection(p);
 return verified===p&&verified.kind==='html'&&disclosureCount(verified.tree)!==undefined?verified as HtmlProjection:undefined;
}
/** Existing verified artifact admission, not a parallel renderer. A rejected
 * static preview must NEVER be rescued by this optional richer presentation.
 * Open-only, SVG, plain source, or static-preview-unavailable documents stay
 * in their existing authorized modes.
 */
const capturedProjections=new WeakMap<VerifiedArtifactDocument,HtmlProjection|undefined>();
export function projectDeclarativeArtifact(doc:VerifiedArtifactDocument):HtmlProjection|undefined{
 if(doc.artifact.kind!=='html'||doc.rendered?.kind!=='htmlDocument'||doc.previewUnavailable||!doc.artifact.actions.includes('preview'))return;
 // Preserve the same sealed projection identity on unchanged owner polls.
 // Do not rebuild real native disclosure state just because the outer view
 // refreshed. An actual new verified receipt/document creates a new key.
 if(capturedProjections.has(doc))return capturedProjections.get(doc);
 const projection=projectDeclarativeDisclosureSource(doc.sourceText);
 capturedProjections.set(doc,projection);
 return projection;
}
