// WebView can select only a host-issued opaque archive row. The trusted host
// retains the exact database revision, cursor, owner scope and artifact index.
import {randomUUID} from 'node:crypto';
import type {QuickAssistantHistoryClient} from './quick_assistant_history_client';
import {QuickAssistantArchiveOutcome as Outcome,type QuickAssistantArchiveSummary,type IndependentChatCursor} from '../../../crates/litshop-rpc/proto/generated/ts/litshop/application/v1/application_pb';
import {decodeQuickHistoryIntent,decodeQuickHistoryState,type QuickHistoryOutcome,type QuickHistoryState} from '../../../ui/webview/src/quick-assistant-history-contract';
const outcome=(o:Outcome):QuickHistoryOutcome=>{switch(o){case Outcome.COMPLETED:return 'completed';case Outcome.CANCELLED:return 'cancelled';case Outcome.INTERRUPTED:return 'interrupted';case Outcome.FAILED:return 'failed';case Outcome.CLOSED:return 'closed';default:throw Error('Invalid archive outcome')}};
export class QuickAssistantHistoryBridge{
 private revision=0;private started=false;private busy=false;private closed=false;private phase:QuickHistoryState['phase']='unavailable';private rows=new Map<string,QuickAssistantArchiveSummary>();
 private before?:bigint;private selected?:QuickAssistantArchiveSummary;private cursor?:IndependentChatCursor;private index?:{name:string;bytes:number}[];private state?:QuickHistoryState;
 constructor(private readonly client:Pick<QuickAssistantHistoryClient,'list'|'read'|'artifacts'>,private readonly publish:(state:QuickHistoryState)=>void){}
 private show(s:Omit<QuickHistoryState,'version'|'type'|'revision'>){if(this.closed)return;const v=decodeQuickHistoryState({version:1,type:'quickAssistant.archive',revision:++this.revision,...s});if(!v)throw Error('Invalid archive projection');this.phase=v.phase;this.state=v;this.publish(v);}
 private unavailable(){this.rows.clear();this.selected=undefined;this.index=undefined;this.before=undefined;this.cursor=undefined;this.show({phase:'unavailable',rows:[],more:false});}
 async start(){if(this.closed)return;if(this.started){if(this.state)this.publish(this.state);return;}this.started=true;await this.run(()=>this.list());}
 private async run(f:()=>Promise<void>){if(this.busy||this.closed)return;this.busy=true;try{await f();}catch{this.unavailable();}finally{this.busy=false}}
 private async list(before?:bigint){
  const page=await this.client.list(before);if(this.closed)return;
  this.rows.clear();this.selected=undefined;this.index=undefined;this.cursor=undefined;this.before=page.nextBefore;
  for(const row of page.chats)this.rows.set(randomUUID(),row);
  this.show({phase:'list',rows:[...this.rows].map(([key,val])=>({key,title:val.title,messageCount:val.messageCount,outcome:outcome(val.outcome)})),more:this.before!==undefined});
 }
 private async read(row:QuickAssistantArchiveSummary,cursor?:IndependentChatCursor){
  const page=await this.client.read(row,cursor);if(this.closed)return;
  const index=cursor&&this.selected===row&&this.index?this.index:(await this.client.artifacts(row)).map(a=>({name:a.displayName,bytes:Number(a.byteCount)}));if(this.closed)return;
  this.selected=row;this.cursor=page.next;this.index=index;this.rows.clear();
  this.show({phase:'detail',rows:[],title:row.title,outcome:outcome(row.outcome),more:this.cursor!==undefined,messages:page.chunks.map(c=>({role:c.human?'user':'assistant',text:c.text,continues:!c.messageComplete})),artifacts:index});
 }
 async receive(raw:unknown){
  const intent=decodeQuickHistoryIntent(raw);if(!intent||this.closed||this.busy||intent.revision!==this.revision)return;
  if(intent.operation==='open'&&this.phase==='list'&&intent.key){const row=this.rows.get(intent.key);if(row)await this.run(()=>this.read(row));}
  else if(intent.operation==='more'&&this.phase==='list'&&this.before!==undefined){const before=this.before;await this.run(()=>this.list(before));}
  else if(intent.operation==='more'&&this.phase==='detail'&&this.cursor&&this.selected){const row=this.selected,cursor=this.cursor;await this.run(()=>this.read(row,cursor));}
  else if(intent.operation==='back'&&this.phase==='detail')await this.run(()=>this.list());
 }
 dispose(){this.closed=true;this.state=undefined;this.rows.clear();this.selected=undefined;this.before=undefined;this.cursor=undefined;this.index=undefined;}
}
