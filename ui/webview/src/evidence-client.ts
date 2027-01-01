import {decodeEvidencePage,decodeEvidenceQuery,type EvidenceQuery,type EvidencePage} from './research-evidence-presentation.js';
export interface EvidenceRequest{version:1;type:'research.evidence.request';requestId:string;query:EvidenceQuery}
export interface EvidenceResponse{version:1;type:'research.evidence.response';requestId:string;page?:EvidencePage}
export class EvidenceClient{
 private next=0;private pending?:{id:string;query:EvidenceQuery;resolve:(v:EvidencePage|undefined)=>void;abort:()=>void;cleanup:()=>void;timer:ReturnType<typeof setTimeout>};
 constructor(private readonly post:(request:EvidenceRequest)=>void){}
 load=(query:EvidenceQuery,signal:AbortSignal):Promise<EvidencePage|undefined>=>{
  if(!decodeEvidenceQuery(query)||signal.aborted)return Promise.resolve(undefined);this.pending?.abort();
  return new Promise(resolve=>{const id='evidence-'+(++this.next);const abort=()=>{if(this.pending?.id!==id)return;clearTimeout(this.pending.timer);signal.removeEventListener('abort',abort);this.pending=undefined;resolve(undefined)};this.pending={id,query,resolve,abort,cleanup:()=>signal.removeEventListener('abort',abort),timer:setTimeout(abort,15000)};signal.addEventListener('abort',abort,{once:true});try{this.post({version:1,type:'research.evidence.request',requestId:id,query})}catch{abort()}});
 };
 receive(raw:unknown){const r=raw as Partial<EvidenceResponse>|undefined;if(!r||typeof r!=='object'||Array.isArray(r)||r.version!==1||r.type!=='research.evidence.response')return false;if(Object.keys(r).some(k=>!['version','type','requestId','page'].includes(k)))return true;
  const p=this.pending;if(!p||r.requestId!==p.id)return true;const value=decodeEvidencePage(r.page,p.query);clearTimeout(p.timer);p.cleanup();this.pending=undefined;p.resolve(value);return true;}
}
