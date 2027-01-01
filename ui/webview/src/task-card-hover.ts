import {decodeTaskCardDetail,decodeTaskCardDetailQuery,type TaskCardDetail,type TaskCardDetailQuery} from './task-card-details.js';
export type TaskCardDetailLoader=(query:TaskCardDetailQuery,signal:AbortSignal)=>Promise<TaskCardDetail|undefined>;
const same=(a:TaskCardDetailQuery|undefined,b:TaskCardDetailQuery)=>!!a&&a.projectId===b.projectId&&a.generation===b.generation&&a.revision===b.revision&&a.taskId===b.taskId&&a.taskRevision===b.taskRevision;
let nextId=0;
/** One lazy, cancellable owner-hover at a time. A successful exact response
 * may populate a tiny same-view cache; a changed view, detached card, or
 * superseded hover never paints late content. No selection or layout change. */
export class TaskCardHover {
 private pending?:AbortController;private timer?:number;private leave?:number;private panel?:HTMLElement;private card?:HTMLElement;private query?:()=>TaskCardDetailQuery|undefined;private originalTitle?:string;private originalDescription?:string;private generation=0;private readonly cache=new Map<string,TaskCardDetail>();private closed=false;
 constructor(private readonly doc:Document,private readonly load:TaskCardDetailLoader,private readonly locale:()=> 'zh-CN'|'en-US'){}
 private get win(){return this.doc.defaultView!;}
 private key(q:TaskCardDetailQuery){return JSON.stringify([q.projectId,q.generation,q.revision,q.taskId,q.taskRevision??null]);}
 private clearLeave(){if(this.leave!==undefined){this.win.clearTimeout(this.leave);this.leave=undefined}}
 private scheduleClose(){this.clearLeave();this.leave=this.win.setTimeout(()=>this.close(),140)}
 bind(card:HTMLElement,query:()=>TaskCardDetailQuery|undefined,title:()=>string){
  const start=()=>{this.clearLeave();if(this.closed||this.card===card&&(this.pending||this.timer!==undefined||this.panel))return;this.close();this.card=card;this.query=query;const q=decodeTaskCardDetailQuery(query());if(!q||!card.isConnected)return;const ticket=++this.generation;this.timer=this.win.setTimeout(()=>{this.timer=undefined;void this.open(card,q,title,ticket)},220)};
  card.addEventListener('pointerenter',start);card.addEventListener('focus',start);card.addEventListener('pointerleave',()=>{if(this.card===card)this.scheduleClose()});card.addEventListener('blur',()=>{if(this.card===card)this.scheduleClose()});card.addEventListener('pointerdown',()=>{if(this.card===card)this.close()});card.addEventListener('keydown',e=>{if(e.key==='Escape'&&this.card===card){e.stopPropagation();this.close()}});
 }
 private valid(card:HTMLElement,q:TaskCardDetailQuery,ticket:number){return !this.closed&&this.card===card&&card.isConnected&&ticket===this.generation&&same(this.query?.(),q)}
 private async open(card:HTMLElement,q:TaskCardDetailQuery,title:()=>string,ticket:number){
  if(!this.valid(card,q,ticket))return;const key=this.key(q);let result=this.cache.get(key);if(!result){const abort=new AbortController();this.pending=abort;try{const raw=await this.load(q,abort.signal);if(abort.signal.aborted||!this.valid(card,q,ticket))return;result=decodeTaskCardDetail(raw,q);if(!result)return;this.cache.set(key,result);while(this.cache.size>24)this.cache.delete(this.cache.keys().next().value!);}catch{return}finally{if(this.pending===abort)this.pending=undefined}}
  if(!result||!this.valid(card,q,ticket))return;this.show(card,result,title());
 }
 private el<K extends keyof HTMLElementTagNameMap>(tag:K,cls:string,text?:string){const n=this.doc.createElement(tag);n.className=cls;if(text!==undefined)n.textContent=text;return n;}
 private show(card:HTMLElement,detail:TaskCardDetail,title:string){const en=this.locale()==='en-US',panel=this.el('div','research-board-detail');panel.id='research-board-detail-'+(++nextId);panel.setAttribute('role','tooltip');panel.append(this.el('div','research-board-detail-title',title),this.el('div','research-board-detail-count','TODO '+detail.todos.length+'/'+detail.total));
  const statuses={pending:en?'Waiting':'等待',running:en?'Running':'进行中',done:en?'Done':'完成',invalidated:en?'Invalidated':'失效',failed:en?'Failed':'失败'};
  for(const todo of detail.todos){const item=this.el('div','research-board-detail-item state-'+todo.status),top=this.el('div','research-board-detail-item-head');top.append(this.el('span','research-board-detail-status',statuses[todo.status]),this.el('span','research-board-detail-name',todo.title));item.append(top);
   const rows:string[]=[];for(const [ms,cn,english] of [[todo.startMs,'开始','Start'],[todo.endMs,'结束','End'],[todo.invalidatedMs,'失效','Invalidated']] as const)if(ms!==undefined)rows.push((en?english:cn)+' '+new Date(ms).toLocaleString(en?'en-US':'zh-CN',{hour12:false}));
   if(todo.elapsedMs!==undefined)rows.push((en?'Elapsed':'历时')+' '+(todo.elapsedMs/1000).toFixed(2)+'s');if(todo.effectiveWork?.measuredMs!==undefined)rows.push((en?'Measured work':'已观测工作')+' '+(todo.effectiveWork.measuredMs/1000).toFixed(2)+'s');if(todo.rounds!==undefined)rows.push((en?'Rounds':'轮次')+' '+todo.rounds);if(todo.toolCalls!==undefined)rows.push((en?'Tools':'工具')+' '+todo.toolCalls);
   if(rows.length)item.append(this.el('div','research-board-detail-times',rows.join(' · ')));if(todo.reason!==undefined)item.append(this.el('div','research-board-detail-reason',todo.reason));panel.append(item);
  }
  if(detail.hasMore)panel.append(this.el('div','research-board-detail-count',en?'Partial retained records':'仅显示已读取的保留记录'));
  this.originalTitle=card.getAttribute('title')??undefined;this.originalDescription=card.getAttribute('aria-describedby')??undefined;card.removeAttribute('title');card.setAttribute('aria-describedby',panel.id);panel.addEventListener('pointerenter',()=>this.clearLeave());panel.addEventListener('pointerleave',()=>this.scheduleClose());this.panel=panel;this.doc.body.append(panel);this.place();this.win.addEventListener('resize',this.onViewport);this.win.addEventListener('scroll',this.onViewport,true);this.doc.addEventListener('keydown',this.escape);
 }
 private readonly escape=(e:KeyboardEvent)=>{if(e.key==='Escape')this.close()};
 private readonly onViewport=(event:Event)=>{if(event.type==='scroll'&&this.panel?.contains(event.target as Node))return;this.close()};
 private place(){if(!this.panel||!this.card)return;const r=this.card.getBoundingClientRect(),W=this.doc.documentElement.clientWidth,H=this.doc.documentElement.clientHeight,p=this.panel;const width=Math.min(340,Math.max(0,W-16));p.style.width=width+'px';p.style.maxHeight=Math.min(420,Math.max(0,H-16))+'px';const actual=p.getBoundingClientRect(),right=r.right+8,left=r.left-8-width,x=right+width<=W-8?right:left>=8?left:Math.max(8,Math.min(W-width-8,r.left)),desiredY=r.top,y=Math.max(8,Math.min(H-actual.height-8,desiredY));p.style.left=x+'px';p.style.top=y+'px';}
 close(){this.generation++;if(this.timer!==undefined){this.win.clearTimeout(this.timer);this.timer=undefined}this.clearLeave();this.pending?.abort();this.pending=undefined;this.panel?.remove();if(this.panel&&this.card){if(this.originalTitle!==undefined)this.card.setAttribute('title',this.originalTitle);else this.card.removeAttribute('title');if(this.originalDescription!==undefined)this.card.setAttribute('aria-describedby',this.originalDescription);else this.card.removeAttribute('aria-describedby')}
  this.panel=undefined;this.card=undefined;this.query=undefined;this.originalTitle=undefined;this.originalDescription=undefined;this.win.removeEventListener('resize',this.onViewport);this.win.removeEventListener('scroll',this.onViewport,true);this.doc.removeEventListener('keydown',this.escape);
 }
 invalidate(){this.close();this.cache.clear()}
 dispose(){if(this.closed)return;this.closed=true;this.invalidate()}
}
