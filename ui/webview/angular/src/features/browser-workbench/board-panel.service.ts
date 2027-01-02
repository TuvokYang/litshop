import { DestroyRef, Injectable, inject, signal } from '@angular/core';
import { projectBoardEvents, type BoardEventBatch, type BoardStreamRecord } from '../../../../src/board-event-journal.js';
import { projectBoardProjection, type BoardGraphProjection } from '../../../../src/board-projection.js';
import type { ActualSource, StreamRect } from '../../../../src/two-phase-conveyor.js';
import type {TaskCardDetailLoader} from '../../../../src/task-card-details.js';
import { BrowserWorkbenchStore } from './browser-workbench-store';

const rect = (value: DOMRect): StreamRect => ({left:value.left,top:value.top,width:value.width,height:value.height});
const checkedId=(value:unknown):value is string=>typeof value==='string'&&/^[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}$/.test(value);

/** One actual canvas scope, one event cursor and one timer. Never
 * fabricate events or use a stale project projection for navigation. */
@Injectable()
export class BoardPanelService {
  private readonly owner=inject(BrowserWorkbenchStore);
  private readonly lifetime=inject(DestroyRef);
  private readonly measure=signal(0);
  readonly availableHeight=this.measure.asReadonly();
  private readonly eventBatch=signal<BoardEventBatch|null>(null);
  readonly events=this.eventBatch.asReadonly();
  readonly snapshot=this.owner.projectSnapshot;
  readonly coordinator=this.owner.coordinator;
  readonly detailLoader:TaskCardDetailLoader=(query,signal)=>this.owner.taskCardDetails(query,signal);
  private closed=false;
  private timer?:ReturnType<typeof setTimeout>;
  private cursor='0';
  private accepted=false;
  private readonly visualAbort=new AbortController();
  private animated=Promise.resolve();
  private pendingVisuals=0;
  private scope?:{projectId:string;generation:string};
  private graph?:HTMLElement;
  constructor(){this.lifetime.onDestroy(()=>{this.closed=true;this.visualAbort.abort();if(this.timer)clearTimeout(this.timer);});}
  attach(body:HTMLElement,graph:HTMLElement):void{
    this.graph=graph;
    const update=()=>this.measure.set(Math.max(0,body.clientHeight));
    update();
    if(typeof ResizeObserver!=='undefined'){
      const observer=new ResizeObserver(update);observer.observe(body);
      this.lifetime.onDestroy(()=>observer.disconnect());
    }
  }
  source(record:BoardStreamRecord):ActualSource|undefined{
    const graph=this.graph;if(!graph?.isConnected||!record.id)return;
    const task=checkedId(record.sourceTaskId)&&record.sourceTaskId===record.taskId&&!record.coordinatorConversationId;
    const main=checkedId(record.sourceCoordinatorId)&&record.sourceCoordinatorId===record.coordinatorConversationId&&record.taskId==='';
    if(task===main)return;
    const key=task?'task:'+record.taskId:'coordinator:'+record.coordinatorConversationId;
    const card=[...graph.querySelectorAll<HTMLElement>('[data-board-node]')].find(node=>node.dataset['boardNode']===key);
    if(!card?.isConnected)return;
    const a=rect(card.getBoundingClientRect()),g=rect(graph.getBoundingClientRect()),doc=graph.ownerDocument;
    const viewport={left:0,top:0,width:doc.documentElement.clientWidth,height:doc.documentElement.clientHeight};
    const x=a.left+a.width/2,y=a.top+a.height-4;
    if(a.width<8||a.height<8||x-4<g.left||x+4>g.left+g.width||y-4<g.top||y+4>g.top+g.height||
       x-4<0||x+4>viewport.width||y-4<0||y+4>viewport.height)return;
    return {eventKey:record.id,card:a,graph:g,viewport};
  }
  start(projection:BoardGraphProjection,accept:(batch:BoardEventBatch,view:BoardGraphProjection,animate:boolean)=>boolean,signalMotion:(record:BoardStreamRecord,abort:AbortSignal)=>Promise<boolean>):void{
    if(this.closed||this.scope)return;
    this.scope={projectId:projection.projectId,generation:projection.generation};
    const same=(p:BoardGraphProjection)=>p.projectId===this.scope?.projectId&&p.generation===this.scope.generation;
    const later=()=>{if(!this.closed)this.timer=setTimeout(()=>{void tick();},1200);};
    const tick=async()=>{
      if(this.closed||this.owner.researchView()!=='board')return;
      if(this.owner.busy()){later();return;}
      // Actual refreshed projection uses the same scope and preserves nodes.
      if(!await this.owner.pollBoard()){if(!this.closed)later();return;}
      const project=this.owner.project(),snapshot=this.owner.projectSnapshot();
      const current=project&&snapshot?projectBoardProjection(project,snapshot,this.owner.coordinator()??undefined):undefined;
      if(this.closed||!current||!same(current))return;
      if(!this.owner.caps()?.researchProgressEvents){later();return;}
      const batch=await this.owner.boardEvents(this.cursor);
      if(this.closed)return;
      if(batch){
        if(!accept(batch,current,!this.accepted&&!batch.historyGap)){
          // A rejected read receipt is not admitted. The next bounded poll
          // asks the same owner from the unchanged cursor; no event, baseline
          // or visual delivery is committed, and no action is retried.
          later();return;
        }
        // Stream receipt first, then optional visual motion. An initial or
        // history-gap baseline never masquerades as a fresh communication.
        if(this.accepted&&!batch.historyGap){
          const records=projectBoardEvents(batch,current,this.owner.locale())??[];
          for(const record of records.filter(record=>!!record.signal)){
            if(this.pendingVisuals>=64)break; // durable rows remain displayed
            this.pendingVisuals++;
            this.animated=this.animated.then(async()=>{
              if(this.closed||this.visualAbort.signal.aborted)return;
              await signalMotion(record,this.visualAbort.signal);
            }).catch(()=>{}).finally(()=>{this.pendingVisuals--;});
          }
        }
        this.eventBatch.set(batch);this.accepted=true;this.cursor=batch.highWaterSequence;
      }
      later();
    };
    void tick();
  }
}
