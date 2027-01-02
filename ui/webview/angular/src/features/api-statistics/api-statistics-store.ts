import {computed, Injectable, signal} from '@angular/core';
import {binApiHistory,taskHeaderMetrics,compactHeaderUsage,series,tokens as tokenSeries,rates as rateSeries,finite,type ApiHistoryBin,type Range,type Series} from '../../../../src/api-statistics-projection.js';
import {formatTokens,type ResearchSnapshot} from '../../../../src/contracts.js';
import type {CoordinatorHistorySnapshot,TaskHistorySnapshot,CoordinatorHistoryTurn} from '../../../../src/coordinator-history-presentation.js';
import type {CoordinatorSnapshot} from '../../../../src/coordinator-presentation.js';

type Locale='zh-CN'|'en-US';
type History=CoordinatorHistorySnapshot|TaskHistorySnapshot;
type Snapshot=Pick<ResearchSnapshot,'projectId'|'taskId'|'revision'|'stats'|'progress'|'locale'>;
export interface ApiStatisticsProjection {
 readonly scope:string;readonly locale:Locale;
 readonly turns:readonly CoordinatorHistoryTurn[];readonly hasMore:boolean;
 readonly summaryRows:readonly {label:string;value:string}[];
 readonly compact:readonly string[];readonly tooltip:string;
}
const labels={
 'zh-CN':{title:'API 速率历史',close:'关闭',group:'时间粒度',hour:'小时',day:'天',tokens:'Token / 缓存',rates:'TPM / RPM',line:'折线图',bar:'柱状图',refresh:'刷新统计',caption:'当前任务的 Token、缓存和执行速率。',partial:'部分历史：仅显示已加载轮次。',select:'请选择指标',empty:'此时段没有已报告的指标',tokenFoot:'按结束时间归档；缺失记录不计作零。',rateFoot:'按结束时间归档；速率按该轮执行时间计算。'},
 'en-US':{title:'API rate history',close:'Close',group:'Time grouping',hour:'Hour',day:'Day',tokens:'Token / Cache',rates:'TPM / RPM',line:'Line chart',bar:'Bar chart',refresh:'Refresh statistics',caption:'Token, cache and execution rates for this task.',partial:'Partial history: loaded turns only.',select:'Select a series',empty:'No reported metrics in this window',tokenFoot:'Grouped by end time; missing values are not zero.',rateFoot:'Grouped by end time; rates use observed turn duration.'},
} as const;
const normalize=(v:string)=>v.replace(/([\d.])K\b/g,'$1k');
function exactHistory(s:Snapshot,h:History|null|undefined,c:CoordinatorSnapshot|null|undefined):History|undefined{
 if(!h||h.projectId!==s.projectId||h.viewRevision!==s.revision)return;
 if('taskId'in h&&h.taskId===s.taskId&&s.progress?.selection==='task'&&h.generation===s.progress.projectGeneration&&h.attemptId===s.progress.lastAttemptId&&s.progress.attempts?.some(a=>a.id===h.attemptId))return h;
 if('conversationId'in h&&c?.main&&c.projectId===s.projectId&&c.viewRevision===s.revision&&c.generation===h.generation&&c.main.conversationId===h.conversationId&&c.main.revision===h.mainRevision&&(
   s.progress===undefined&&s.taskId===c.main.conversationId||
   s.progress?.selection==='project'&&s.progress.projectGeneration===c.generation&&(s.taskId===s.projectId||s.taskId===c.main.conversationId)
 ))return h;
 return;
}
/** Native/preview owners have already decoded snapshots. Recheck exact
 * retained generation, attempt or coordinator revision before charting
 * historical turns. Actual live usage remains summary only, never points. */
export function projectApiStatistics(snapshot:Snapshot,history?:History|null,coordinator?:CoordinatorSnapshot|null,locale:Locale=snapshot.locale??'zh-CN'):ApiStatisticsProjection{
 const exact=exactHistory(snapshot,history,coordinator),metrics=taskHeaderMetrics(snapshot,exact),en=locale==='en-US';
 // The legacy sixth slot is an unreported task cost, not a real measurement.
 // Do not add an empty amount slot or an account-balance-as-cost warning to
 // the new UI; an actual reported balance remains a separately labelled row.
 const raw=compactHeaderUsage(snapshot,exact).slice(0,5).map(normalize);
 const compact=raw.map((value,index)=>en&&index<3?(['Input','Output','Cache'][index]+value.slice(value.indexOf(':'))):value);
 const english:Record<string,string>={'读取':'Read tokens','输入':'Input tokens','输出':'Output tokens','读缓存':'Cache read','写缓存':'Cache write','缓存':'Cache hit','缓存命中率':'Cache hit','平均 TPS':'Average TPS','最高 TPS':'Peak TPS','轮次':'Turns','模型调用（观测）':'Observed model calls','工具轮次（观测）':'Observed tool rounds','工具调用（观测）':'Observed tool calls','已链接历时':'Observed duration','工具轮次':'Tool rounds','工具调用':'Tool calls','余额':'Balance','已读结束轮次历时':'Recorded duration','开始':'Started','结束':'Ended','失效':'Invalidated','工作':'Work'};
 const chinese:Record<string,string>={'已链接历时':'已观测历时','已读结束轮次历时':'已记录历时'};
 const summaryRows=metrics.metrics.map(row=>({label:(en?english[row.label]:chinese[row.label])??row.label,value:normalize(en?row.value.replace('（部分）',' (partial)'):row.value)}));
 const execution=snapshot.progress?.execution;
 const coverage=execution?(en?`Recorded turns ${execution.linkedPhysicalTurns}/${execution.archivedPhysicalStarts}; missing values omitted`:`已记录轮次 ${execution.linkedPhysicalTurns}/${execution.archivedPhysicalStarts}；未报告数据不计入`):metrics.coverage&&exact?(en?`Loaded turns ${exact.turns.length}/${exact.totalTurns}; missing values omitted`:`已加载轮次 ${exact.turns.length}/${exact.totalTurns}；未报告数据不计入`):'';
 const reported=compact.filter(value=>!value.endsWith(':—'));
 const tpm=raw[4]!=='TPM:—'?(en?'TPM = reported input and output tokens / observed duration (minutes)':'TPM = 已报告的输入和输出 Token / 实际历时（分钟）'):'';
 const tooltip=[reported.join('  '),coverage,tpm].filter(Boolean).join(' · ')||(en?'No reported statistics':'暂无已报告统计');
 return {scope:JSON.stringify([snapshot.projectId,snapshot.taskId,snapshot.progress?.projectGeneration??coordinator?.generation??null]),
  locale,turns:exact?.availability==='available'?exact.turns:[],hasMore:!!exact?.hasMore,summaryRows,compact,tooltip};
}
interface GraphLabel{x:number;y:number;text:string;anchor:string}
interface Point{cx:number;cy:number;r:number}
interface Bar{x:number;y:number;width:number;height:number}
interface ChartSeries{key:Series;path:string;points:Point[];bars:Bar[]}
interface ChartHit{id:number;x:number;y:number;width:number;height:number;summary:string}
interface Chart{width:number;height:number;grid:{x1:number;x2:number;y1:number;y2:number}[];labels:GraphLabel[];series:ChartSeries[];hits:ChartHit[]}
const left=48,right=493,top=16,bottom=175;
function buildChart(bins:ApiHistoryBin[],visible:readonly Series[],speed:boolean,bars:boolean,range:Range,locale:Locale):Chart|undefined{
 if(!bins.some(b=>visible.some(k=>finite(b.values[k]))))return;
 const en=locale==='en-US',label=(k:Series)=>series[k][en?1:0],x=(i:number)=>left+(i+.5)*(right-left)/bins.length;
 const secondary=(k:Series)=>k==='hit'||k==='rpm',rightKey=speed?'rpm':'hit';
 const max=(keys:readonly Series[])=>Math.max(1,...bins.flatMap(b=>keys.map(k=>b.values[k]??0)));
 const maxLeft=max(visible.filter(k=>!secondary(k))),maxRight=speed?max(['rpm']):100;
 const y=(k:Series,n:number)=>bottom-n/(secondary(k)?maxRight:maxLeft)*(bottom-top);
 const format=(k:Series,n:number)=>k==='hit'?n.toFixed(2)+'%':normalize(formatTokens(n));
 const common:Intl.DateTimeFormatOptions={month:'2-digit',day:'2-digit'};
 const tm=new Intl.DateTimeFormat(locale,range==='day'?{...common,timeZone:'UTC'}:{...common,hour:'2-digit',minute:'2-digit',hourCycle:'h23'});
 const g:Chart={width:540,height:211,grid:[],labels:[],series:[],hits:[]};
 for(let j=0;j<=4;j++){
  const yt=bottom-(bottom-top)*j/4;g.grid.push({x1:left,x2:right,y1:yt,y2:yt});
  if(visible.some(k=>!secondary(k)))g.labels.push({x:left-6,y:yt+3,text:normalize(formatTokens(maxLeft*j/4)),anchor:'end'});
  if(visible.includes(rightKey))g.labels.push({x:right+6,y:yt+3,text:speed?normalize(formatTokens(maxRight*j/4)):(25*j)+'%',anchor:'start'});
 }
 g.labels.push({x:left,y:bottom+20,text:tm.format(bins[0]!.start),anchor:'start'},{x:right,y:bottom+20,text:tm.format(bins.at(-1)!.start),anchor:'end'});
 const summaries=bins.map(b=>tm.format(b.start)+'–'+tm.format(b.end)+'   '+visible.map(k=>label(k)+' '+(finite(b.values[k])?format(k,b.values[k]!):'—')).join('   '));
 for(const [idx,key] of visible.entries()){
  const row:ChartSeries={key,path:'',points:[],bars:[]},bw=Math.min(12,((right-left)/bins.length-6)/visible.length);
  bins.forEach((b,i)=>{const n=b.values[key];if(!finite(n))return;const px=x(i),py=y(key,n);
   if(bars){const inset=(idx-(visible.length-1)/2)*bw;if(n===0)row.points.push({cx:px+inset,cy:bottom,r:2});else row.bars.push({x:px+inset-bw/2,y:py,width:bw-1,height:bottom-py});}
   else{row.path+=(i>0&&finite(bins[i-1]!.values[key])?'L':'M')+px+' '+py+' ';row.points.push({cx:px,cy:py,r:2.5});}
  });
  g.series.push(row);
 }
 bins.forEach((b,i)=>{if(b.turns)g.hits.push({id:b.start,x:x(i)-(right-left)/(2*bins.length),y:top,width:(right-left)/bins.length,height:bottom-top,summary:summaries[i]!});});
 return g;
}
export function anchoredStatisticsPosition(pane:Pick<DOMRectReadOnly,'left'|'top'|'right'|'bottom'>,size:{width:number;height:number},viewport:{width:number;height:number}):{x:number;y:number}|undefined{
 if(![pane.left,pane.top,pane.right,pane.bottom,size.width,size.height,viewport.width,viewport.height].every(Number.isFinite)||viewport.width<=0||viewport.height<=0||size.width<=0||size.height<=0)return;
 const center=(lo:number,hi:number,d:number,extent:number)=>Math.max(12+d/2,Math.min(extent-12-d/2,(Math.max(0,lo)+Math.min(extent,hi))/2));
 return {x:center(pane.left,pane.right,size.width,viewport.width),y:center(pane.top,pane.bottom,size.height,viewport.height)};
}
@Injectable()
export class ApiStatisticsStore{
 private source=signal<ApiStatisticsProjection|undefined>(undefined);
 private rangeState=signal<Range>('hour');
 private speedState=signal(false);
 private barsState=signal(false);
 private hidden=signal<ReadonlySet<Series>>(new Set(['total']));
 private hovered=signal<ChartHit|undefined>(undefined);
 private center=signal<{x:number;y:number}|undefined>(undefined);
 readonly range=this.rangeState.asReadonly();
 readonly speed=this.speedState.asReadonly();
 readonly bars=this.barsState.asReadonly();
 readonly centerX=computed(()=>this.center()?.x??null);
 readonly centerY=computed(()=>this.center()?.y??null);
 readonly copy=computed(()=>labels[this.source()?.locale??'zh-CN']);
 readonly legend=computed(()=>{const en=this.source()?.locale==='en-US';return (this.speed()?rateSeries:tokenSeries).map(key=>({key,label:series[key][en?1:0],active:!this.hidden().has(key)}));});
 readonly graph=computed(()=>buildChart(binApiHistory(this.source()?.turns??[],this.range()),this.legend().filter(k=>k.active).map(k=>k.key),this.speed(),this.bars(),this.range(),this.source()?.locale??'zh-CN'));
 readonly viewBox=computed(()=>{const graph=this.graph();return graph?`0 0 ${graph.width} ${graph.height}`:'';});
 readonly missing=computed(()=>this.legend().some(k=>k.active)?this.copy().empty:this.copy().select);
 readonly hint=computed(()=>{const hovered=this.hovered();return hovered&&this.graph()?.hits.includes(hovered)?hovered.summary:this.speed()?this.copy().rateFoot:this.copy().tokenFoot;});
 readonly hasMore=computed(()=>!!this.source()?.hasMore);
 readonly summaryRows=computed(()=>this.source()?.summaryRows??[]);
 update(value:ApiStatisticsProjection):void{
  if(this.source()?.scope!==value.scope){this.resetOptions();this.center.set(undefined);}
  if(this.source()!==value)this.hovered.set(undefined);
  this.source.set(value);
 }
 resetOptions():void{this.rangeState.set('hour');this.speedState.set(false);this.barsState.set(false);this.hidden.set(new Set(['total']));this.hovered.set(undefined);}
 setRange(range:unknown):void{if(range==='hour'||range==='day'){this.rangeState.set(range);this.hovered.set(undefined);}}
 showRates(rate:boolean):void{this.speedState.set(rate);this.hovered.set(undefined);}
 showBars(bars:boolean):void{this.barsState.set(bars);this.hovered.set(undefined);}
 toggle(key:Series):void{if(!this.legend().some(item=>item.key===key))return;this.hidden.update(old=>{const next=new Set(old);if(next.has(key))next.delete(key);else next.add(key);return next;});this.hovered.set(undefined);}
 hover(hit?:ChartHit):void{if(!hit||this.graph()?.hits.includes(hit))this.hovered.set(hit);}
 anchor(pane:DOMRectReadOnly,dialog:DOMRectReadOnly,viewport:{width:number;height:number}):void{
  const next=anchoredStatisticsPosition(pane,dialog,viewport),prior=this.center();
  if(!next&&prior||next&&(!prior||Math.abs(next.x-prior.x)>.5||Math.abs(next.y-prior.y)>.5))this.center.set(next);
 }
 clearAnchor():void{this.center.set(undefined);}
}
