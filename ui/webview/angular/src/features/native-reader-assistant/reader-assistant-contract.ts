/** The exact private native dialog projection. There is no ordinary browser
 * URL, generic IPC, model selection, approval, or selected-text input. */
export type ReaderPurpose = 'translation'|'conversation'|'summary';
export type ReaderPhase = 'missing-model'|'failed'|'review-required'|'context-limited'|'archive-limited'|'saving'|'completed'|'stopping'|'running'|'incomplete'|'loading'|'closed'|'ready';
export interface ReaderMessage {readonly role:'user'|'assistant';readonly text:string}
export type ReaderSource = {readonly kind:'pdf';readonly page:number}|{readonly kind:'html'|'markdown'};
export interface ReaderAssistantSnapshot {
  readonly version:1;readonly scope:string;readonly revision:string;readonly purpose:ReaderPurpose;
  readonly source:ReaderSource;readonly selectedText:string;readonly messages:readonly ReaderMessage[];
  readonly question:string|null;readonly answer:string|null;readonly phase:ReaderPhase;
  readonly commands:{readonly send:boolean;readonly stop:boolean};
  readonly context:{readonly used:string;readonly size:string}|null;
  readonly cached:boolean;readonly saved:boolean;
}
export type ReaderAssistantCommand = {readonly version:1;readonly scope:string;readonly revision:string;readonly command:{readonly kind:'send';readonly question:string}|{readonly kind:'stop'}};
export interface NativeReaderAssistantPort {
  /** Provided only by the separately attached physical owned child. */
  readonly scope:string;
  read(signal:AbortSignal):Promise<unknown>;
  command(command:ReaderAssistantCommand,signal:AbortSignal):Promise<void>;
}
const uuid=/^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/;
const max64=18446744073709551615n;
const utf8=new TextEncoder();
const bytes=(s:string)=>utf8.encode(s).length;
export function validQuestion(s:string):boolean{return !!s.trim()&&!s.includes('\0')&&bytes(s.trim())<=16384;}
function shape(v:unknown,keys:readonly string[]):v is Record<string,unknown>{
  return !!v&&typeof v==='object'&&!Array.isArray(v)&&Object.keys(v).length===keys.length&&keys.every(k=>Object.hasOwn(v,k));
}
function counter(v:unknown,positive=false):v is string{
  return typeof v==='string'&&/^(0|[1-9][0-9]{0,19})$/.test(v)&&BigInt(v)<=max64&&(!positive||v!=='0');
}
function safeText(v:unknown,max:number):v is string{return typeof v==='string'&&!v.includes('\0')&&v.length<=max&&bytes(v)<=max;}
const phases=new Set<string>(['missing-model','failed','review-required','context-limited','archive-limited','saving','completed','stopping','running','incomplete','loading','closed','ready']);
export function decodeReaderAssistantSnapshot(v:unknown,scope:string):ReaderAssistantSnapshot|null{
  if(!shape(v,['version','scope','revision','purpose','source','selectedText','messages','question','answer','phase','commands','context','cached','saved'])||
    v.version!==1||v.scope!==scope||!uuid.test(scope)||!counter(v.revision,true)||
    (v.purpose!=='translation'&&v.purpose!=='conversation'&&v.purpose!=='summary')||
    !safeText(v.selectedText,16384)||!validQuestion(v.selectedText)||
    !(v.question===null||safeText(v.question,16384))||!(v.answer===null||safeText(v.answer,262144))||
    typeof v.phase!=='string'||!phases.has(v.phase)||typeof v.cached!=='boolean'||typeof v.saved!=='boolean'||
    !Array.isArray(v.messages)||v.messages.length>512||!shape(v.commands,['send','stop'])||
    typeof v.commands.send!=='boolean'||typeof v.commands.stop!=='boolean'||(v.commands.send&&v.commands.stop))return null;
  if(v.purpose!=='conversation'&&(v.messages.length!==0||v.question!==null||v.commands.send||v.commands.stop))return null;
  if(v.commands.stop&&v.phase!=='running'&&v.phase!=='failed')return null;
  if(v.commands.send&&['review-required','running','loading','saving','stopping','missing-model'].includes(v.phase))return null;
  if(v.cached&&(v.purpose==='conversation'||!v.saved||v.phase!=='completed'))return null;
  if(!(shape(v.source,['kind','page'])&&v.source.kind==='pdf'&&typeof v.source.page==='number'&&Number.isSafeInteger(v.source.page)&&v.source.page>0&&v.source.page<=4294967295)&&
     !(shape(v.source,['kind'])&&(v.source.kind==='html'||v.source.kind==='markdown')))return null;
  if(v.context!==null&&!(shape(v.context,['used','size'])&&counter(v.context.used)&&counter(v.context.size,true)))return null;
  let total=0;
  for(const m of v.messages){
    if(!shape(m,['role','text'])||(m.role!=='assistant'&&m.role!=='user')||!safeText(m.text,262144))return null;
    total+=bytes(m.text);if(total>2097152)return null;
  }
  // Return detached data, not an externally mutable transport object.
  return structuredClone(v) as unknown as ReaderAssistantSnapshot;
}
