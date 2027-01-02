// Ephemeral, bounded browser inbox. Only closed, actual preview error codes
// enter history; never retain raw daemon errors, credentials, paths or queries.
import type {previewErrorCategory} from './browser-host.js';
export type NotificationCategory=ReturnType<typeof previewErrorCategory>;
export type NotificationSource='workbench'|'library'|'research';
type Locale='zh-CN'|'en-US';
type Severity='warning'|'error';
interface Entry {id:number;source:NotificationSource;category:NotificationCategory;time:number;severity:Severity;unread:boolean}
const categories:Record<NotificationCategory,{zh:string;en:string;severity:Severity}>={
 'library-reload-reset':{zh:'上次的文献浏览位置未能完整恢复，请重新确认。',en:'The previous library view could not be fully restored. Check your selection.',severity:'warning'},
 transport:{zh:'无法连接到预览服务。请检查服务是否运行。',en:'Unable to connect to the preview service. Check that it is running.',severity:'error'},
 'http-stale':{zh:'数据已变化。请刷新后重新选择。',en:'The data has changed. Refresh and select again.',severity:'warning'},
 'http-unavailable':{zh:'预览服务无法完成此请求。',en:'The preview service could not complete this request.',severity:'error'},
 projection:{zh:'收到的数据未通过校验，未显示该内容。',en:'The returned data failed validation and was not displayed.',severity:'error'},
 'too-large':{zh:'返回的数据超出当前预览限制。',en:'The returned data exceeded the preview limit.',severity:'warning'},
 'invalid-json':{zh:'预览服务返回了无效数据。',en:'The preview service returned invalid data.',severity:'error'},
 unexpected:{zh:'当前操作未完成，请重新查看后再试。',en:'The operation did not complete. Review the current view before retrying.',severity:'error'},
};
export function notificationText(e:Pick<Entry,'category'>,locale:Locale){return categories[e.category][locale==='en-US'?'en':'zh']}
export function notificationSource(source:NotificationSource,locale:Locale){return locale==='en-US'?({workbench:'Workbench',library:'Library',research:'Research'})[source]:({workbench:'工作台',library:'文献库',research:'研究'})[source]}
export class BrowserNotificationInbox{
 private rows:Entry[]=[];private nextId=1;private until?:number;
 open=false;muted=false;
 get history():readonly Readonly<Entry>[]{return this.rows}
 get badge():'normal'|Severity{return this.rows.some(e=>e.unread&&e.severity==='error')?'error':this.rows.some(e=>e.unread&&e.severity==='warning')?'warning':'normal'}
 record(category:NotificationCategory,source:NotificationSource,time:number){
  const severity=categories[category].severity;
  const entry={id:this.nextId++,source,category,time,severity,unread:!this.open};
  this.rows=[entry,...this.rows].slice(0,64);
  this.until=!this.open&&!this.muted?time+(severity==='error'?20_000:8_000):undefined;
 }
 transient(now:number){return this.until!==undefined&&now<this.until?this.rows[0]:undefined}
 dismissTransient(){this.until=undefined}
 show(){this.open=true;this.rows=this.rows.map(e=>({...e,unread:false}));this.dismissTransient()}
 hide(){this.open=false}
 toggleMuted(){this.muted=!this.muted;if(this.muted)this.dismissTransient()}
 clear(){this.rows=[];this.dismissTransient()}
 remove(id:number){if(this.rows[0]?.id===id)this.dismissTransient();this.rows=this.rows.filter(e=>e.id!==id)}
}

// Logical focus belongs to an existing action or a specific in-memory entry,
// never to the translated label or its current DOM index.
export type NotificationFocus={action:'mute'|'clear'|'close'}|{action:'remove';id:number;index:number};
export function notificationFocusAfterUpdate(previous:NotificationFocus|undefined,ids:readonly number[]):NotificationFocus|undefined{
 if(!previous)return undefined; // focus outside the inbox must not move
 if(previous.action==='clear')return ids.length?previous:{action:'close'};
 if(previous.action!=='remove')return previous;
 const retained=ids.indexOf(previous.id);
 if(retained>=0)return {action:'remove',id:previous.id,index:retained};
 if(!ids.length)return {action:'close'};
 // On removal/eviction focus the nearest remaining row at the old visual
 // index (the previous row if the removed row was last).
 const index=Math.max(0,Math.min(previous.index,ids.length-1));
 return {action:'remove',id:ids[index]!,index};
}
