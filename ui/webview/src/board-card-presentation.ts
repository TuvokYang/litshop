import type {CoordinatorMain} from './coordinator-presentation.js';
import {formatTokens,taskDisplayTitle,type ProgressTaskRow,type Role} from './contracts.js';
/** Later exact host projections may expose these optional fields. The
 * decoder/authority remains the host's responsibility; the graph additionally
 * checks the retained project generation and exact task identity before
 * displaying their contents. Never infer a role from a name/title. */
type BoardAssignedRole={projectId:string;projectGeneration:string|number|bigint;role:Role;name:string};
type BoardCommittedSummary={source?:{projectId:string;projectGeneration:string|number|bigint;taskId:string};title:string;overview:string;committedAtMs?:number|string|bigint};
type BoardPresentationTask=ProgressTaskRow&{assignedRole?:BoardAssignedRole;committedSummary?:BoardCommittedSummary};
export interface BoardCardMetric {label:string;value:string;description:string;basis:'task'|'turn'|'observed'}
export interface BoardCardPresentation {role?:Role;roleSource?:'actual'|'assigned';agentName?:string;status:string;todoCount:string;todoFraction:number;summary?:string;summaryTitle?:string;metrics:BoardCardMetric[];latestTurn?:number;tooltip:string[]}
const validRole=(value:unknown):value is Role=>value==='coordinator'||value==='executor'||value==='reviewer'||value==='verifier'||value==='writer'||value==='researcher';
const realNumber=(v:unknown):v is number=>typeof v==='number'&&Number.isFinite(v)&&v>=0;
const compactToken=(n:number)=>formatTokens(n).replace(/K$/,'k');
const integerNumber=(n:number)=>String(Math.trunc(n));
const duration=(ms:number)=>ms>=3600000?(ms/3600000).toFixed(2)+'h':ms>=120000?(ms/60000).toFixed(2)+'m':(ms/1000).toFixed(2)+'s';
const roleNames:Record<Role,[string,string]>={coordinator:['协调者','Coordinator'],executor:['执行器','Executor'],reviewer:['审查器','Reviewer'],verifier:['验证器','Verifier'],writer:['写作','Writer'],researcher:['研究器','Researcher']};
/** Pure typed presentation: latest-turn metrics are explicitly identified as
 * such, never silently relabelled as task totals. Missing numbers produce no
 * visible cell; explicit zero remains a real reported zero. */
export function boardCardPresentation(task:ProgressTaskRow, scope:{projectId:string;generation:string},locale:'zh-CN'|'en-US'):BoardCardPresentation{
 const t:BoardPresentationTask=task,en=locale==='en-US';const statuses={pending:en?'Waiting':'等待',claimed:en?'Claimed':'已领取',running:en?'Running':'进行中',completed:en?'Completed':'完成',failed:en?'Failed':'失败',cancelled:en?'Cancelled':'取消',interrupted:en?'Interrupted':'中断',invalidated:en?'Invalidated':'失效'};
 const exact=(p:{projectId:string;projectGeneration:string|number|bigint}|undefined)=>!!p&&p.projectId===scope.projectId&&String(p.projectGeneration)===scope.generation;
 const actualRole=validRole(t.actualAgent?.role)?t.actualAgent!.role:undefined,assigned=exact(t.assignedRole)&&validRole(t.assignedRole?.role)?t.assignedRole:undefined,role=actualRole??(!t.actualAgent?assigned?.role:undefined),roleSource=actualRole?'actual' as const:role?'assigned' as const:undefined,agentName=t.actualAgent?.name??(!t.actualAgent?assigned?.name:undefined);
 const committed=t.committedSummary?.source?.taskId===t.id&&exact(t.committedSummary.source)?t.committedSummary:undefined;
 const metrics:BoardCardMetric[]=[],lines:string[]=[taskDisplayTitle(t.title,t.permanentTitle),...(taskDisplayTitle(t.title,t.permanentTitle)!==t.title?[(en?'Original task: ':'原始任务：')+t.title]:[]),statuses[t.status],(en?'TODO ':'TODO ')+t.todoCounts.done+'/'+t.todoCounts.total];
 if(role)lines.push(roleNames[role][en?1:0]+(roleSource==='assigned'?(en?' (assigned, not started)':'（已指派，未启动）'):'')+(agentName?' · '+agentName:''));else if(agentName)lines.push(agentName);
 const add=(label:string,n:unknown,format:(v:number)=>string,description:string,basis:BoardCardMetric['basis']='turn')=>{if(!realNumber(n))return;const value=format(n);metrics.push({label,value,description,basis});};
 const turn=t.latestTurn,st=turn?.stats,x=t.execution;
 if(x){const observed=en?'Observed cumulative: ':'累计观测：';const fields=[['IN',x.inputTotal,compactToken,en?'Total input tokens':'输入Token'],['Read',x.inputTotal===undefined?x.read:undefined,compactToken,en?'Read tokens, not total input':'Read Token非总输入'],['OUT',x.write,compactToken,en?'Output tokens':'输出Token'],['',x.cacheHitPercent,(n:number)=>n.toFixed(2)+'%',en?'Cache hit':'缓存命中'],['TPS',x.averageWallTps,(n:number)=>n.toFixed(2),en?'Wall average TPS':'已链接平均TPS'],['RPM',x.observedWallRpm,(n:number)=>n.toFixed(2),en?'Observed wall RPM':'已链接RPM'],[en?'Turns':'轮次',x.linkedPhysicalTurns,integerNumber,en?'Linked physical turns':'已链接物理轮'],[en?'Tools':'工具',x.distinctObservedToolCalls,integerNumber,en?'Distinct observed tool calls':'实际观测工具调用']] as const;for(const [label,n,format,description] of fields)add(label,n,format,observed+description,'observed');lines.push((en?'Observed coverage: ':'累计观测覆盖：')+x.linkedPhysicalTurns+'/'+x.archivedPhysicalStarts+(en?' recorded starts':' 已归档开始'))}
 else if(turn){add(turn.inputTotal!==undefined?'IN':'Read',turn.inputTotal??st?.read,compactToken,turn.inputTotal!==undefined?(en?'Reported total input tokens':'已报告总输入Token'):(en?'Reported read tokens, not total input':'已报告Read Token，非输入总量'));add('OUT',st?.write,compactToken,en?'Reported output tokens':'已报告输出Token');add('',st?.cacheHitPercent,n=>n.toFixed(2)+'%',en?'Cache hit rate':'缓存命中率');add('TPS',st?.averageTps,n=>n.toFixed(2),en?'Average tokens/s':'平均TPS');add('RPM',st?.rpm,n=>n.toFixed(2),en?'Requests/min':'每分钟请求');}
 const taskWall=realNumber(t.times?.startedMs)&&realNumber(t.times?.endedMs)&&t.times!.endedMs!>=t.times!.startedMs!?t.times!.endedMs!-t.times!.startedMs!:undefined;
 if(taskWall!==undefined)add(en?'Time':'时长',taskWall,duration,en?'Task wall duration':'任务实际起止墙钟时长','task');else if(turn)add(en?'Turn':'轮时',turn.elapsedMs,duration,en?'Recorded turn duration':'最近记录轮次时长');
 if(turn&&!x){add(en?'Rounds':'轮次',st?.rounds,integerNumber,en?'Reported tool rounds':'已报告工具轮次');add(en?'Tools':'工具',st?.toolCalls,integerNumber,en?'Reported tool calls':'已报告工具调用');add('P',turn.providerTools?.started,integerNumber,en?'Provider calls started':'Provider已开始调用');add('N',turn.nativeTools?.started,integerNumber,en?'Native calls started':'Native已开始调用');}
 for(const [key,cn,english] of [['startedMs','开始','Started'],['endedMs','结束','Ended'],['invalidatedMs','失效','Invalidated']] as const){const ms=t.times?.[key];if(realNumber(ms)&&ms<=8640000000000000)lines.push((en?english:cn)+' '+new Date(ms).toLocaleString(locale,{hour12:false}));}
 if(t.effectiveWork?.measuredMs!==undefined&&realNumber(t.effectiveWork.measuredMs))lines.push((en?'Observed effective work only ':'已观测有效工作（非完整时长） ')+duration(t.effectiveWork.measuredMs));
 if(turn&&metrics.some(m=>m.basis==='turn')){const basis={provider_turn:en?'Provider turn':'供应商单轮',observed_model_calls:en?'Observed model calls':'已观察模型调用',legacy_response_unknown_scope:en?'Legacy / scope unknown':'旧记录 / 口径未知',unreported:en?'Unreported':'未报告'};lines.push((en?'Latest recorded turn ':'最近记录轮次 ')+turn.turn+' · '+basis[turn.tokenBasis]+(turn.toolCountsTruncated?(en?' · Tool counts partial':' · 工具记录不完整'):''));}
 for(const m of metrics)lines.push(m.description+' '+m.value+(m.basis==='turn'?(en?' (turn)':'（轮次）'):m.basis==='observed'?(en?' (observed)':'（累计观测）'):''));
 if(committed?.overview)lines.push(committed.title+'\n'+committed.overview);
 return {role,roleSource,agentName,status:statuses[t.status],todoCount:t.todoCounts.done+'/'+t.todoCounts.total,todoFraction:t.todoCounts.total?Math.min(1,t.todoCounts.done/t.todoCounts.total):0,summary:committed?.overview||undefined,summaryTitle:committed?.title||undefined,metrics,latestTurn:turn&&metrics.some(m=>m.basis==='turn')?turn.turn:undefined,tooltip:lines};
}
export function boardCoordinatorPresentation(main:CoordinatorMain,locale:'zh-CN'|'en-US'):BoardCardPresentation{
 const en=locale==='en-US',title=main.title??main.name,counts=main.todoCounts,status=({reserved:en?'Recorded reservation':'已保留',active:en?'Recorded active':'已记录活动',closed:en?'Closed':'已关闭',interrupted:en?'Interrupted':'已中断'} as const)[main.phase];
 const tooltip=[title,main.name,status,counts.done+'/'+counts.total,...(main.summary?[main.summary]:[]),...main.todos.map(t=>({pending:en?'Pending':'等待',running:en?'Running':'进行中',done:en?'Done':'完成',invalidated:en?'Invalidated':'失效',failed:en?'Failed':'失败'} as const)[t.status]+' · '+t.title)];
 return {role:'coordinator',roleSource:'actual',agentName:main.name,status,todoCount:counts.done+'/'+counts.total,todoFraction:counts.total?counts.done/counts.total:0,summary:main.summary,metrics:[],tooltip};
}
