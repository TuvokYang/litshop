/** API usage of the selected task. This view never synthesizes historical
 * points from current session/account counters. Its callers own scope & RPC. */
import type {CoordinatorHistoryTurn, HistoryMetrics} from './coordinator-history-presentation.js';
import {formatTokens} from './contracts.js';

type Range = 'hour' | 'day';
type Series = 'input'|'output'|'total'|'readCache'|'writeCache'|'hit'|'tpm'|'rpm';
type Values = Partial<Record<Series,number>>;
export interface ApiHistoryBin {start:number;end:number;turns:number;values:Values}
export interface ApiStatisticsOptions {
  turns:readonly CoordinatorHistoryTurn[]; hasMore?:boolean;
  summaryRows?:readonly {label:string;value:string}[];
  onClose:()=>void;onRefresh?:()=>void;locale?:'zh-CN'|'en-US';
}
const series:{[K in Series]:[string,string]}={
  total:['Token 总数','Total tokens'],input:['输入','Input'],output:['输出','Output'],readCache:['缓存读取','Cache read'],
  writeCache:['缓存写入','Cache write'],hit:['缓存命中率','Cache hit'],tpm:['TPM','TPM'],rpm:['RPM','RPM']
};
const tokens:Series[]=['input','output','readCache','writeCache','hit','total'],rates:Series[]=['tpm','rpm'];
const finite=(n:unknown):n is number=>typeof n==='number'&&Number.isFinite(n)&&n>=0;
const count=(n:unknown):n is number=>finite(n)&&Number.isSafeInteger(n);
type Metrics=HistoryMetrics & {tokenBasis?:string;elapsedMs?:number};
function metrics(turn:CoordinatorHistoryTurn):Metrics|undefined{return turn.metrics}
function validTokens(m:Metrics|undefined){return m&&m.tokenBasis!=='unreported'&&m.tokenBasis!=='legacy_response_unknown_scope'}
function total(rows:readonly CoordinatorHistoryTurn[],get:(t:CoordinatorHistoryTurn)=>number|undefined){
  let sum=0;for(const row of rows){const v=get(row);if(!count(v)||!count(sum+v))return undefined;sum+=v}return sum;
}
function values(rows:readonly CoordinatorHistoryTurn[]):Values{
  if(!rows.length)return {};
  const sum=(k:'inputTotal'|'write'|'readCache'|'writeCache')=>total(rows,r=>{const m=metrics(r);return validTokens(m)?m?.[k]:undefined});
  const input=sum('inputTotal'),output=sum('write'),cache=sum('readCache'),writes=sum('writeCache');
  const v:Values={input,output,readCache:cache,writeCache:writes};
  // Ratios aggregate denominators rather than averaging percentages.
  if(input!==undefined&&input>0&&cache!==undefined&&cache<=input)v.hit=100*cache/input;
  else if(rows.length===1){const m=metrics(rows[0]!);if(validTokens(m)&&finite(m?.cacheHitPercent)&&m.cacheHitPercent<=100)v.hit=m.cacheHitPercent}
  // These are observed rates during turns, not bucket totals divided by an
  // arbitrary 5 minutes/2 hours of idle time, nor account rate limits.
  const wall=total(rows,r=>{const m=metrics(r);const dt=m?.elapsedMs??((r.endedMs??NaN)-r.startedMs);return dt>0?dt:undefined});
  if(wall&&input!==undefined&&output!==undefined&&count(input+output)&&rows.every(r=>['provider_turn','observed_model_calls'].includes(metrics(r)?.tokenBasis??'')))
    v.tpm=(input+output)*60000/wall;
  if(input!==undefined&&output!==undefined&&count(input+output))v.total=input+output;
  // Only count reported model calls where the provider adapter observed the
  // denominator. Unobserved calls (0 with no RPM) are not zero traffic.
  if(rows.every(r=>{const m=metrics(r);return m&&count(m.observedModelCalls)&&m.observedModelCalls>0&&finite(m.rpm)&&m.rpm>0})){
    const calls=total(rows,r=>metrics(r)?.observedModelCalls);
    const minutes=rows.reduce((n,r)=>n+metrics(r)!.observedModelCalls/metrics(r)!.rpm!,0);
    if(calls!==undefined&&minutes>0&&Number.isFinite(minutes))v.rpm=calls/minutes;
  }
  return v;
}
/** Window anchored to last observed completion (not the clock at reload).
 * 24 hourly or 30 daily nonoverlapping buckets; incomplete history remains labelled.
 * No turns, or an unreported component within a bucket, yields a gap. */
export function binApiHistory(turns:readonly CoordinatorHistoryTurn[],range:Range):ApiHistoryBin[]{
  const ended=turns.filter(t=>count(t.endedMs)&&t.endedMs>0&&t.endedMs<=8640000000000000&&t.endedMs>=t.startedMs);
  if(!ended.length)return [];
  const step=range==='day'?86400000:3600000,periods=range==='day'?30:24;
  const latest=ended.reduce((n,t)=>Math.max(n,t.endedMs!),0);
  const start=(Math.floor(latest/step)-periods+1)*step;
  const groups:CoordinatorHistoryTurn[][]=Array.from({length:periods},()=>[]);
  for(const t of ended){const i=Math.floor((t.endedMs!-start)/step);if(i>=0&&i<periods)groups[i]!.push(t)}
  return groups.map((rs,i)=>({start:start+i*step,end:start+(i+1)*step,turns:rs.length,values:values(rs)}));
}

const make=<K extends keyof HTMLElementTagNameMap>(tag:K,cls?:string,txt?:string)=>{
  const e=document.createElement(tag);if(cls)e.className=cls;if(txt!==undefined)e.textContent=txt;return e
};
const svg=<K extends keyof SVGElementTagNameMap>(tag:K,attrs:Record<string,string|number>={})=>{
  const e=document.createElementNS('http://www.w3.org/2000/svg',tag);for(const [k,v] of Object.entries(attrs))e.setAttribute(k,String(v));return e
};
const icon=(d:string)=>{
 const s=svg('svg',{viewBox:'0 0 18 18',width:16,height:16,'aria-hidden':'true'});s.append(svg('path',{d,fill:'none',stroke:'currentColor','stroke-width':1.5,'stroke-linecap':'round','stroke-linejoin':'round'}));return s
};
export function createApiStatisticsPanel(opts:ApiStatisticsOptions){
  const en=opts.locale==='en-US',l=(zh:string,english:string)=>en?english:zh;
  const label=(k:Series)=>series[k][en?1:0];
  const root=make('dialog','api-statistics');root.setAttribute('aria-modal','true');root.setAttribute('aria-label',l('API 速率历史','API rate history'));
  const head=make('div','aps-heading'),title=make('h3','',root.getAttribute('aria-label')!);
  const controls=make('div','aps-controls'),legend=make('div','aps-legend'),chart=make('div','aps-chart');
  const hint=make('p','aps-point');hint.setAttribute('aria-live','polite');
  const close=make('button','aps-icon');close.type='button';close.title=l('关闭','Close');close.setAttribute('aria-label',close.title);close.append(icon('M4 4l10 10M14 4L4 14'));close.onclick=opts.onClose;close.autofocus=true;
  head.append(title,close);
  const select=make('select');select.setAttribute('aria-label',l('时间粒度','Time grouping'));
  for(const [key,txt] of [['hour',l('小时','Hour')],['day',l('天','Day')]] as const){const o=make('option','',txt);o.value=key;select.append(o)}
  let speed=false,bars=false,range:Range='hour';const hidden=new Set<Series>(['total']);
  const button=(txt:string,fn:()=>void,path?:string)=>{
    const b=make('button',path?'aps-icon':'aps-mode');b.type='button';b.setAttribute('aria-label',txt);b.title=txt;
    if(path)b.append(icon(path));else b.textContent=txt;b.onclick=fn;return b
  };
  const tokenButton=button(l('Token / 缓存','Token / Cache'),()=>{speed=false;render()});
  const rateButton=button('TPM / RPM',()=>{speed=true;render()});
  const line=button(l('折线图','Line chart'),()=>{bars=false;render()},'M2 13l5-6 4 3 5-7');
  const bar=button(l('柱状图','Bar chart'),()=>{bars=true;render()},'M3 15V9m5 6V4m5 11V7');
  const modes=make('div','aps-group'),types=make('div','aps-group');modes.append(tokenButton,rateButton);types.append(line,bar);
  controls.append(select,modes,types);
  if(opts.onRefresh)controls.append(button(l('刷新统计','Refresh statistics'),opts.onRefresh,'M14 5a6 6 0 1 0 1 7M14 2v4h-4'));
  select.onchange=()=>{range=select.value==='day'?'day':'hour';render()};
  const note=make('p','aps-caption',l('当前任务的 Token、缓存和执行速率。','Token, cache and execution rates for this task.'));
  root.append(head,note,controls,legend,chart,hint);
  const partial=make('small','aps-partial',l('部分历史：仅显示已加载轮次。','Partial history: loaded turns only.'));partial.hidden=!opts.hasMore;root.append(partial);
  if(opts.summaryRows?.length){const dl=make('dl','aps-summary');for(const x of opts.summaryRows){dl.append(make('dt','',x.label),make('dd','',x.value))}root.append(dl)}
  // showModal supplies native top-layer stacking and background inertness.
  root.addEventListener('cancel',e=>{e.preventDefault();opts.onClose()});
  root.addEventListener('keydown',e=>{
    if(e.key==='Escape'){e.preventDefault();e.stopPropagation();opts.onClose();return}
    if(e.key!=='Tab')return;
    const focusables=root.querySelectorAll<HTMLElement|SVGElement>('button:not(:disabled), select:not(:disabled), [tabindex="0"]');
    const first=focusables[0],last=focusables[focusables.length-1],at=root.ownerDocument.activeElement;
    if(e.shiftKey&&at===first){e.preventDefault();last?.focus()}
    if(!e.shiftKey&&at===last){e.preventDefault();first?.focus()}
  });
  const outside=(e:MouseEvent)=>{const r=root.getBoundingClientRect();return e.target===root&&(e.clientX<r.left||e.clientX>=r.right||e.clientY<r.top||e.clientY>=r.bottom)};
  let pressedBackdrop=false;
  root.addEventListener('pointerdown',e=>{pressedBackdrop=outside(e)});
  root.addEventListener('pointercancel',()=>{pressedBackdrop=false});
  root.addEventListener('click',e=>{if(pressedBackdrop&&outside(e))opts.onClose();pressedBackdrop=false});
  function render(){
    for(const [el,on] of [[tokenButton,!speed],[rateButton,speed],[line,!bars],[bar,bars]] as const)el.setAttribute('aria-pressed',String(on));
    const keys=speed?rates:tokens,visible=keys.filter(k=>!hidden.has(k));
    legend.replaceChildren();for(const k of keys){
      const b=button(label(k),()=>{hidden.has(k)?hidden.delete(k):hidden.add(k);render();legend.querySelector<HTMLButtonElement>('[data-series="'+k+'"]')?.focus()});b.className='aps-key';b.dataset.series=k;b.setAttribute('aria-pressed',String(!hidden.has(k)));b.prepend(make('i'));legend.append(b)
    }
    chart.replaceChildren();hint.replaceChildren();
    const bins=binApiHistory(opts.turns,range);const valid=bins.some(b=>visible.some(k=>finite(b.values[k])));
    if(!valid){chart.append(make('p','aps-empty',!visible.length?l('请选择指标','Select a series'):l('此时段没有已报告的指标','No reported metrics in this window')));return}
    const width=540,height=211,left=48,right=493,top=16,bottom=175;
    const graph=svg('svg',{viewBox:'0 0 '+width+' '+height,role:'group','aria-label':root.getAttribute('aria-label')!});
    const x=(i:number)=>left+(i+0.5)*(right-left)/bins.length;
    const secondary=(k:Series)=>k==='hit'||k==='rpm';const rightKey=speed?'rpm':'hit';
    const max=(ks:Series[])=>Math.max(1,...bins.flatMap(b=>ks.map(k=>b.values[k]??0)));
    const maxLeft=max(visible.filter(k=>!secondary(k))),maxRight=speed?max(['rpm']):100;
    const y=(k:Series,n:number)=>bottom-n/(secondary(k)?maxRight:maxLeft)*(bottom-top);
    const text=(x0:number,y0:number,t:string,align:string)=>{const e=svg('text',{x:x0,y:y0,'text-anchor':align});e.textContent=t;graph.append(e)};
    const format=(k:Series,n:number)=>k==='hit'?n.toFixed(2)+'%':formatTokens(n);
    const common: Intl.DateTimeFormatOptions={month:'2-digit',day:'2-digit'};
    const tm=new Intl.DateTimeFormat(en?'en-US':'zh-CN',range==='day'?{...common,timeZone:'UTC'}:{...common,hour:'2-digit',minute:'2-digit',hourCycle:'h23'});
    for(let j=0;j<=4;j++){
      const yt=bottom-(bottom-top)*j/4;graph.append(svg('line',{x1:left,x2:right,y1:yt,y2:yt,class:'aps-grid'}));
      if(visible.some(k=>!secondary(k)))text(left-6,yt+3,formatTokens(maxLeft*j/4),'end');
      if(visible.includes(rightKey))text(right+6,yt+3,speed?formatTokens(maxRight*j/4):(25*j)+'%','start')
    }
    text(left,bottom+20,tm.format(bins[0]!.start),'start');text(right,bottom+20,tm.format(bins[bins.length-1]!.start),'end');
    const summaries=bins.map(b=>tm.format(b.start)+'–'+tm.format(b.end)+'   '+visible.map(k=>label(k)+' '+(finite(b.values[k])?format(k,b.values[k]!):'—')).join('   '));
    for(const [idx,k] of visible.entries()){
      const g=svg('g',{'data-series':k,class:'aps-series'});let path='';
      const bw=Math.min(12,((right-left)/bins.length-6)/visible.length);
      bins.forEach((b,i)=>{const n=b.values[k];if(!finite(n))return;const px=x(i),py=y(k,n);
        if(bars){
          const inset=(idx-(visible.length-1)/2)*bw;
          if(n===0)g.append(svg('circle',{cx:px+inset,cy:bottom,r:2}));else g.append(svg('rect',{x:px+inset-bw/2,y:py,width:bw-1,height:bottom-py}))
        }else{
          path+=(i>0&&finite(bins[i-1]!.values[k])?'L':'M')+px+' '+py+' ';
          g.append(svg('circle',{cx:px,cy:py,r:2.5}))
        }
      });if(!bars&&path)g.prepend(svg('path',{d:path}));graph.append(g)
    }
    bins.forEach((b,i)=>{if(!b.turns)return;const hit=svg('rect',{x:x(i)-(right-left)/(2*bins.length),y:top,width:(right-left)/bins.length,height:bottom-top,class:'aps-hit',tabindex:0,role:'img','aria-label':summaries[i]!});
      const show=()=>{hint.textContent=summaries[i]!};hit.addEventListener('pointerenter',show);hit.addEventListener('focus',show);hit.addEventListener('click',show);graph.append(hit)});
    const foot=speed?l('按结束时间归档；速率按该轮执行时间计算。','Grouped by end time; rates use observed turn duration.'):l('按结束时间归档；缺失记录不计作零。','Grouped by end time; missing values are not zero.');
    hint.textContent=foot;graph.addEventListener('pointerleave',()=>{hint.textContent=foot});chart.append(graph)
  }
  render();return Object.assign(root,{updateHistory(turns:ApiStatisticsOptions['turns'],hasMore?:boolean){
    if(turns===opts.turns&&hasMore===opts.hasMore)return;
    opts={...opts,turns,hasMore};partial.hidden=!hasMore;
    const active=root.ownerDocument.activeElement;
    const key=active?.closest('.aps-key')?.getAttribute('data-series');
    render();
    if(key)legend.querySelector<HTMLButtonElement>('[data-series="'+key+'"]')?.focus();
    else if(active&&!active.isConnected)close.focus({preventScroll:true})
  }});
}

/** Native dialogs occupy the viewport top layer; anchor this one to the live
 * conversation rather than to the viewport or the trigger button. */
export function anchorApiStatistics(dialog:HTMLDialogElement,pane:Element|null):()=>void{
  const win=dialog.ownerDocument?.defaultView;
  if(!pane||!win||!pane.getBoundingClientRect)return ()=>{};
  let observer:ResizeObserver|undefined;
  const release=()=>{observer?.disconnect();win.removeEventListener('resize',place);win.removeEventListener('scroll',place,true)};
  const place=()=>{
    if(!dialog.isConnected||!dialog.open){release();return}
    const r=pane.getBoundingClientRect(),box=dialog.getBoundingClientRect();
    const width=dialog.ownerDocument.documentElement.clientWidth,height=dialog.ownerDocument.documentElement.clientHeight;
    const center=(lo:number,hi:number,size:number,extent:number)=>{
      const visibleCenter=(Math.max(0,lo)+Math.min(extent,hi))/2;
      return Math.max(12+size/2,Math.min(extent-12-size/2,visibleCenter));
    };
    dialog.style.left=center(r.left,r.right,box.width,width)+'px';
    dialog.style.top=center(r.top,r.bottom,box.height,height)+'px';
  };
  place();
  if(win.ResizeObserver){
    observer=new win.ResizeObserver(place);
    for(let el:Element|null=pane;el;el=el.parentElement)observer.observe(el);
    observer.observe(dialog);
  }
  win.addEventListener('resize',place);win.addEventListener('scroll',place,true);
  return release;
}
