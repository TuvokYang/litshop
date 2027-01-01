import * as vscode from 'vscode';
import {create} from '@bufbuild/protobuf';
import {NativeTaskReplacementDraftSchema,ResearchRole,ResearchTaskStatus,ResearchTodoStatus,type NativeTaskReplacementDraft,type ReviewNativeTaskReplacement,type NativeReplacementTaskView} from '../../../crates/litshop-rpc/proto/generated/ts/litshop/application/v1/application_pb';
import {taskDisplayTitle,validPermanentTaskTitle} from '../../../ui/webview/src/contracts';
import {validReplacementDraft,replacementApprovalVisible as visible} from './native_task_replacement_model';

const clean=(v:string,max:number,multiline=false)=>!!v.trim()&&Buffer.byteLength(v)<=max&&!(multiline?/[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f-\u009f]/u:/\p{Cc}/u).test(v)&&!/\p{Cs}/u.test(v);
const t=(zh:boolean,a:string,b:string)=>zh?a:b;
const status=(s:ResearchTaskStatus,zh:boolean)=>({
 [ResearchTaskStatus.PENDING]:t(zh,'待执行','Pending'),[ResearchTaskStatus.CLAIMED]:t(zh,'已领取','Claimed'),[ResearchTaskStatus.RUNNING]:t(zh,'运行中','Running'),
 [ResearchTaskStatus.SUCCEEDED]:t(zh,'已完成','Completed'),[ResearchTaskStatus.FAILED]:t(zh,'失败','Failed'),[ResearchTaskStatus.CANCELLED]:t(zh,'取消','Cancelled'),[ResearchTaskStatus.INTERRUPTED]:t(zh,'中断','Interrupted'),[ResearchTaskStatus.INVALIDATED]:t(zh,'失效','Invalidated')
} as Record<number,string>)[s];
const roleName=(r:ResearchRole,zh:boolean)=>({[ResearchRole.EXECUTOR]:t(zh,'执行器','Executor'),[ResearchRole.VERIFIER]:t(zh,'校验器','Verifier'),[ResearchRole.REVIEWER]:t(zh,'审查器','Reviewer'),[ResearchRole.WRITER]:t(zh,'写作者','Writer'),[ResearchRole.RESEARCHER]:t(zh,'研究器','Researcher')} as Record<number,string>)[r];
/** Draft is entered through native VS Code widgets, never a WebView value.
 * V1 native VS Code has no reviewed replacement evidence picker, so it
 * supplies an explicitly empty selection; old unresolved TODOs are held by
 * the actual core review, not invented here. */
export async function collectReplacementDraft(zh:boolean,current:()=>boolean):Promise<NativeTaskReplacementDraft|undefined>{
 const field=async(title:string,prompt:string,validate:(v:string)=>boolean)=>{
  if(!current())return;const value=await vscode.window.showInputBox({title,prompt,ignoreFocusOut:true,validateInput:v=>validate(v)?undefined:t(zh,'请检查内容与长度','Check content and length')});return current()?value:undefined;
 };
 const title=await field(t(zh,'后继任务名称 (1/4)','Successor task title (1/4)'),t(zh,'不超过16字，固定标题','Permanent title, at most 16 Unicode characters'),validPermanentTaskTitle);if(title===undefined)return;
 const prompt=await field(t(zh,'新任务指令 (2/4)','New task instruction (2/4)'),t(zh,'新的工作目标，不复制旧执行过程','New work goal; no old execution copied'),v=>clean(v,16*1024,true));if(prompt===undefined)return;
 const reason=await field(t(zh,'续接原因 (3/4)','Replacement reason (3/4)'),t(zh,'为何将旧任务归档并新建后继任务','Why archive the old task and create a successor'),v=>clean(v,1024)&&v.trim()===v);if(reason===undefined)return;
 const summary=await field(t(zh,'历史续接摘要 (4/4)','Archived context summary (4/4)'),t(zh,'最多128字的用户审核上下文；不自动复制文献或附件','At most 128 characters of owner-reviewed context; no automatic reference or artifact copy'),v=>clean(v,512)&&v.trim()===v&&Array.from(v).length<=128);if(summary===undefined)return;
 const draft=create(NativeTaskReplacementDraftSchema,{title,prompt,reason,summary,references:[],artifacts:[]});
 return current()&&validReplacementDraft(draft)?draft:undefined;
}
function taskLine(task:NativeReplacementTaskView,zh:boolean){
 const display=taskDisplayTitle(task.authoredTitle,task.permanentTitle);
 return visible(display)+' · '+status(task.status,zh)+(display!==task.authoredTitle?' · '+t(zh,'原始：','Authored: ')+visible(task.authoredTitle):'');
}
/** Called only after strict independent exact request + reverse review
 * digests and old/new/role/dependencies/evidence have been checked. */
export async function confirmNativeTaskReplacement(review:Readonly<ReviewNativeTaskReplacement>,zh:boolean,current:()=>boolean):Promise<boolean>{
 const p=review.preview,old=p?.oldTask;if(!current()||!p||!old||!p.role)return false;
 const sections=[
  t(zh,'归档旧任务：','Archive old task: ')+taskLine(old,zh),
  t(zh,'新建待执行任务：','Create pending successor: ')+visible(p.newTitle),
  t(zh,'相同角色：','Same role: ')+roleName(p.role.role,zh)+' · '+visible(p.role.name)+' · '+visible(p.profileName),
  t(zh,'新任务指令：','New author instruction: ')+visible(p.newPrompt),
  t(zh,'续接原因：','Replacement reason: ')+visible(p.reason),
  t(zh,'用户审核的历史续接：','Owner-reviewed archived context: ')+visible(p.summary),
  t(zh,'保留上游依赖：','Retained upstream dependencies: ')+(p.dependencies.map(x=>taskLine(x,zh)).join('\n')||t(zh,'无','None')),
  t(zh,'保留父任务：','Retained parent: ')+(p.parent?taskLine(p.parent,zh):t(zh,'无','None')),
  t(zh,'旧未完成事项（仅作为续接上下文）：','Old unresolved TODOs (context only): ')+(p.remainingTodos.map(x=>visible(x.title)+' · '+(x.status===ResearchTodoStatus.RUNNING?t(zh,'进行中','Running'):t(zh,'待处理','Pending'))).join('\n')||t(zh,'无','None')),
  t(zh,'核定关联文献：','Reviewed references: ')+(p.references.map(r=>(r.doi!==undefined?visible(r.doi):t(zh,'已选文献','Selected reference'))+(r.locator.case==='pdfPage'?' · '+t(zh,'页 ','Page ')+r.locator.value:r.locator.case==='sectionTitle'?' · '+visible(r.locator.value):'')).join('\n')||t(zh,'无新增选择','No additional selection')),
  t(zh,'核定成果附件：','Reviewed artifacts: ')+(p.artifacts.map(a=>visible(a.relativePath)).join('\n')||t(zh,'无新增选择','No additional selection')),
  t(zh,'旧历史及其原始证据保留不变；不复制程序权限，不修改依赖，不启动新任务。','Original history and evidence remain unchanged. No tool grants are copied, no dependencies retargeted, and no new task is launched.')
 ];
 const apply=t(zh,'应用并归档','Apply and archive');
 const choice=await vscode.window.showWarningMessage(t(zh,'审核新任务续接','Review task replacement'),{modal:true,detail:sections.join('\n\n')},apply);
 return choice===apply&&current();
}
