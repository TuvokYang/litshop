// Load the production document from the shared component bundle, never the
// independently runnable preview fixture. This module changes only resource
// transport and CSP; the shared component owns all visual DOM.
import { randomBytes } from 'node:crypto';
const escapeAttr=(value:string)=>value.replace(/[&<>"']/g,c=>({'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;',"'":'&#39;'}[c]!));
const researchStyles=['gallery.css','research.css','rich-content.css','api-statistics.css'] as const;
const libraryStyles=['gallery.css','library.css'] as const;
export type ProductionResources={
  cspSource:string;scriptUri:string;styles:Record<'gallery.css'|'research.css'|'rich-content.css'|'api-statistics.css',string>|Record<'gallery.css'|'library.css',string>;nonce?:string;variant?:'research'|'library';
};
/** Rewrite only the exact production bundle's static resource references.
 * LocalResourceRoots in the provider additionally fence all ES module/icon
 * loads. CSS inline styles are needed for the shared dynamic ring/input sizing;
 * script inline/eval, remote connect, frame, command and form access are denied. */
export function productionWebviewHtml(template:string,resources:ProductionResources){
  const nonce=resources.nonce??randomBytes(24).toString('base64');
  if(!/^[A-Za-z0-9+/=_-]{16,128}$/.test(nonce))throw new Error('Invalid Webview nonce');
  if(!/^[A-Za-z0-9*._:/+@%=-]+$/.test(resources.cspSource))throw new Error('Invalid Webview source');
  if(template.length>65536||!template.includes('<main id="workspace"></main>')||/preview\.js|<base\b|<iframe\b|\son\w+\s*=/i.test(template))throw new Error('Invalid shared production document');
  const styles=resources.variant==='library'?libraryStyles:researchStyles;
  const scripts=[...template.matchAll(/<script\b[^>]*>[\s\S]*?<\/script\s*>/gi)];
  const expectedScript=resources.variant==='library'?'<script type="module" src="library-index.js"></script>':'<script type="module" src="index.js"></script>';
  if(scripts.length!==1||scripts[0][0]!==expectedScript)throw new Error('Unexpected script in shared production document');
  const links=[...template.matchAll(/<(?:link|img)\b[^>]*>/gi)].map(m=>m[0]);
  if(links.length!==styles.length||styles.some(name=>!links.includes('<link rel="stylesheet" href="'+name+'">')))throw new Error('Unexpected shared production assets');
  const policies=[...template.matchAll(/<meta\s+http-equiv="Content-Security-Policy"\s+content="[^"]*"\s*>/gi)];
  if(policies.length!==1)throw new Error('Shared production CSP missing');
  const source=resources.cspSource;
  const policy=["default-src 'none'","base-uri 'none'","object-src 'none'","connect-src 'none'","form-action 'none'",
    "frame-src 'none'","worker-src 'none'",`img-src ${source}${resources.variant==='library'?'':' data:'}`,`font-src ${source}`,
    `style-src ${source} 'unsafe-inline'`,`script-src ${source} 'nonce-${nonce}'`].join('; ');
  let result=template.replace(policies[0][0],'<meta http-equiv="Content-Security-Policy" content="'+escapeAttr(policy)+'">');
  for(const name of styles){const uri=(resources.styles as Partial<Record<string,string>>)[name];if(!uri)throw new Error('Missing local stylesheet');result=result.replace('href="'+name+'"','href="'+escapeAttr(uri)+'"');}
  return result.replace(expectedScript,'<script type="module" nonce="'+escapeAttr(nonce)+'" src="'+escapeAttr(resources.scriptUri)+'"></script>');
}

/** Package direct Angular library owner entry. Its network permission is
 * identical to the existing library inspector (strictly no connect). */
export function angularLibraryWebviewHtml(resources:{cspSource:string;scriptUri:string;styleUri:string;locale:'zh-CN'|'en-US';nonce?:string}){
  const nonce=resources.nonce??randomBytes(24).toString('base64');
  if(!/^[A-Za-z0-9+/=_-]{16,128}$/.test(nonce)||!/^[A-Za-z0-9*._:/+@%=-]+$/.test(resources.cspSource))throw new Error('Invalid Angular Webview resource policy');
  if(!resources.scriptUri||!resources.styleUri)throw new Error('Angular owner bundle missing');
  const source=resources.cspSource;
  const policy=["default-src 'none'","base-uri 'none'","object-src 'none'","connect-src 'none'","form-action 'none'",
    "frame-src 'none'","worker-src 'none'",`img-src ${source}`,`font-src ${source}`,`style-src ${source} 'unsafe-inline'`,`script-src ${source} 'nonce-${nonce}'`].join('; ');
  return '<!doctype html><html lang="'+escapeAttr(resources.locale)+'"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><meta http-equiv="Content-Security-Policy" content="'+escapeAttr(policy)+'"><link rel="stylesheet" href="'+escapeAttr(resources.styleUri)+'"><title>Litshop</title></head><body><lit-app></lit-app><script type="module" nonce="'+escapeAttr(nonce)+'" src="'+escapeAttr(resources.scriptUri)+'"></script></body></html>';
}

export type AngularOwnerKind='research'|'settings'|'independent'|'native-research'|'quick-history';
const angularBody:Record<AngularOwnerKind,string>={research:'research-body',settings:'agent-settings-native-body',independent:'native-independent-body','native-research':'native-research-body','quick-history':'quick-history-body'};
/** Exact owner endpoint, no general HTML, no network or remote command grants. */
export function angularOwnerWebviewHtml(r:{owner:AngularOwnerKind;cspSource:string;scriptUri:string;styleUri:string;locale:'zh-CN'|'en-US';nonce?:string}){
 const nonce=r.nonce??randomBytes(24).toString('base64'),source=r.cspSource,body=angularBody[r.owner];
 if(!body||!r.scriptUri||!r.styleUri||!/^[A-Za-z0-9+/=_-]{16,128}$/.test(nonce)||!/^[A-Za-z0-9*._:/+@%=-]+$/.test(source))throw Error('Invalid Angular owner resources');
 const imageData=['research','independent','native-research'].includes(r.owner)?' data:':'';
 const policy=["default-src 'none'","base-uri 'none'","object-src 'none'","connect-src 'none'","form-action 'none'","frame-src 'none'","worker-src 'none'",`img-src ${source}${imageData}`,`font-src ${source}`,`style-src ${source} 'unsafe-inline'`,`script-src ${source} 'nonce-${nonce}'`].join('; ');
 return '<!doctype html><html lang="'+escapeAttr(r.locale)+'"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><meta http-equiv="Content-Security-Policy" content="'+escapeAttr(policy)+'"><link rel="stylesheet" href="'+escapeAttr(r.styleUri)+'"><title>Litshop</title></head><body class="'+body+'"><main id="workspace"></main><script type="module" nonce="'+escapeAttr(nonce)+'" src="'+escapeAttr(r.scriptUri)+'"></script></body></html>';
}
