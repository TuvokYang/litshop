import * as vscode from 'vscode';
import {
  ApplicationClient, canonicalScope, createOperation, editOperation, type MutationOperation, type Scope, RpcProblem,
} from './rpc';
import { currentWorkspace, hostProbe } from './host';
import { editMetadata, receiptLabel, ReviewDocuments, uncertainReceipt } from './metadata_ui';
import { RecoveryLedger, LEDGER_KEY, scopeFingerprint, proposalFingerprint, unresolved } from './recovery_ledger';
import type { ItemCursor, ItemSummary, ResearchSummary, MutationReceipt, MutationReview } from '../../../crates/litshop-rpc/proto/generated/ts/litshop/application/v1/application_pb';

type Row =
  | {kind:'item'; item:ItemSummary; generation:number}
  | {kind:'study'; study:ResearchSummary; generation:number}
  | {kind:'more'; tree:'library'|'research'; generation:number}
  | {kind:'field'; label:string; detail?:string};
const field = (label:string,detail?:string):Row => ({kind:'field',label,detail});
const safeLabel = (v:string) => v.replace(/[\u0000-\u001f\u007f]/g,' ').slice(0,384);
function userError(e:unknown):string {
  if (e instanceof RpcProblem) return e.code === undefined ? e.message : `Application request rejected (RPC ${e.code}).`;
  return 'Litshop could not complete this operation.';
}
class ReadTree implements vscode.TreeDataProvider<Row>, vscode.Disposable {
  private change = new vscode.EventEmitter<Row|undefined>();
  readonly onDidChangeTreeData=this.change.event;
  private rows:Row[]=[];
  private cursor?:ItemCursor|string;
  private loaded=false;
  private generation=0;
  private loading?:Promise<void>;
  private details = new Map<string,Promise<Row[]>>();
  query='';
  constructor(readonly kind:'library'|'research',private readonly client:()=>ApplicationClient|undefined,private readonly report:(message:string)=>void){}
  reset() {
    this.generation++; this.rows=[];this.cursor=undefined;this.loaded=false;this.loading=undefined;this.details.clear();
    this.change.fire(undefined);
  }
  dispose(){ this.generation++;this.change.dispose();this.details.clear(); }
  async getChildren(element?:Row):Promise<Row[]> {
    const c=this.client();
    if (!c || c.isClosed) return [];
    if (element) {
      if(element.kind!=='item'||element.generation!==this.generation) return [];
      if(this.kind!=='library')return [];
      let detail=this.details.get(element.item.id);
      if(!detail){
        const generation=this.generation;
        detail=c.get(element.item.id).then(item=>{
          if(this.generation!==generation||c!==this.client()||c.isClosed)return [];
          const data:Row[]=[];
          for (const [name,value] of [
            ['Authors',item.creators.join('; ')],['DOI',item.doi?.value],['Date',item.date?.value],
            ['Publication',item.publication?.value],['Type',item.itemType?.value],
          ] as const) if(value) data.push(field(name,safeLabel(value)));
          data.push(field('Attachments',String(item.attachments)),field('Notes',String(item.notes)),field('Annotations',String(item.annotations)));
          return data;
        }).catch(e=>{
          if(this.generation===generation&&c===this.client()){this.report(userError(e));this.details.delete(element.item.id);}
          return [];
        });
        // Bound detail repository across expansion and long paging sessions.
        if(this.details.size>=128)this.details.clear();
        this.details.set(element.item.id,detail);
      }
      return detail;
    }
    if (this.kind==='research'&&!c.capabilities.researchRead)return [field('No research root selected')];
    if(!this.loaded) await this.page();
    return [...this.rows,...(this.cursor!==undefined?[{kind:'more',tree:this.kind,generation:this.generation} as Row]:[])];
  }
  private page():Promise<void>{
    if(this.loading)return this.loading;
    const c=this.client(), generation=this.generation;
    if(!c||c.isClosed)return Promise.resolve();
    // Read one page only; no uncontrolled full-library fetch.
    const work = async()=>{
      try{
        if(this.kind==='library'){
          const after=this.cursor as ItemCursor|undefined;
          const p= this.query ? await c.search(this.query,after) : await c.list(after);
          if(generation!==this.generation||c!==this.client()||c.isClosed)return;
          this.rows.push(...p.items.map(item=>({kind:'item',item,generation} as Row)));
          this.cursor=p.next;
        }else{
          const p=await c.studies(this.cursor as string|undefined);
          if(generation!==this.generation||c!==this.client()||c.isClosed)return;
          this.rows.push(...p.projects.map(study=>({kind:'study',study,generation} as Row)));
          this.cursor=p.next?.value;
        }
        this.loaded=true;
        if(this.rows.length>=4096 && this.cursor!==undefined){this.cursor=undefined;this.rows.push(field('Result limit reached','Use search or a narrowed library view.'));}
      }catch(e){ if(generation===this.generation&&c===this.client()){this.report(userError(e));this.loaded=true;} }
    };
    this.loading=work().finally(()=>{if(generation===this.generation)this.loading=undefined;});
    return this.loading;
  }
  currentItem(candidate:unknown):ItemSummary|undefined{
    return this.rows.find((row):row is Extract<Row,{kind:'item'}>=>row===candidate&&row.kind==='item'&&row.generation===this.generation)?.item;
  }
  async more(generation:number){
    if(generation!==this.generation||this.cursor===undefined)return;
    await this.page(); if(generation===this.generation)this.change.fire(undefined);
  }
  getTreeItem(row:Row):vscode.TreeItem{
    if(row.kind==='item'){
      const item=new vscode.TreeItem(safeLabel(row.item.title)||'Untitled',vscode.TreeItemCollapsibleState.Collapsed);
      item.id=`literature:${row.item.id}`;item.contextValue='litshop.item';item.iconPath=new vscode.ThemeIcon('book');item.description=`r${row.item.revision}`;
      return item;
    }
    if(row.kind==='study'){
      const item=new vscode.TreeItem(safeLabel(row.study.name)||'Untitled');
      item.id=`research:${row.study.id}`;item.iconPath=new vscode.ThemeIcon('folder-library');item.description=`${row.study.references} refs`;
      return item;
    }
    if(row.kind==='more'){
      const item=new vscode.TreeItem('Load More');item.iconPath=new vscode.ThemeIcon('chevron-down');
      item.command={command:'litshop.more',title:'Load More',arguments:[row.tree,row.generation]};return item;
    }
    const item=new vscode.TreeItem(row.label);item.description=row.detail;return item;
  }
}
class Workbench implements vscode.Disposable {
  private client?:ApplicationClient;
  private scope?:Scope;
  private reviewDocs=new ReviewDocuments();
  private ledger:RecoveryLedger;
  private ledgerWarningShown=false;
  private operationBusy=false;
  private eventTimer?:ReturnType<typeof setTimeout>;
  private receipts=new Map<string,MutationReceipt>();
  private uncertain?:{scope:Scope;operation:MutationOperation};
  private active=false;
  private disposed=false;
  private connectAbort?:AbortController;
  private library:ReadTree;
  private research:ReadTree;
  private disposables:vscode.Disposable[]=[];
  constructor(context:vscode.ExtensionContext){
    // VS Code extension-scoped local state; this key is never registered for settings sync.
    this.ledger=new RecoveryLedger({read:()=>context.globalState.get(LEDGER_KEY),write:state=>Promise.resolve(context.globalState.update(LEDGER_KEY,state))});
    const report=(message:string)=>void vscode.window.showErrorMessage(message);
    this.library=new ReadTree('library',()=>this.client,report);
    this.research=new ReadTree('research',()=>this.client,report);
    const libView=vscode.window.createTreeView('litshop.library',{treeDataProvider:this.library});
    const studyView=vscode.window.createTreeView('litshop.research',{treeDataProvider:this.research});
    this.disposables.push(this.library,this.research,libView,studyView,this.reviewDocs);
    const handle=(func:()=>unknown)=>()=>Promise.resolve().then(func).catch(e=>report(userError(e)));
    this.disposables.push(
      vscode.commands.registerCommand('litshop.connect',handle(()=>this.connect(false))),
      vscode.commands.registerCommand('litshop.connectWriter',handle(()=>this.connect(true))),
      vscode.commands.registerCommand('litshop.createItem',handle(()=>this.mutate())),
      vscode.commands.registerCommand('litshop.editItem',(row:unknown)=>row===undefined?report('Choose a current literature item'):this.mutate(row).catch(e=>report(userError(e)))),
      vscode.commands.registerCommand('litshop.revokeWriter',handle(()=>this.revoke())),
      vscode.commands.registerCommand('litshop.reconcileMutation',handle(()=>this.reconcile())),
      vscode.commands.registerCommand('litshop.disconnect',handle(()=>this.disconnect())),
      vscode.commands.registerCommand('litshop.refresh',handle(()=>this.refresh())),
      vscode.commands.registerCommand('litshop.search',handle(()=>this.search())),
      vscode.commands.registerCommand('litshop.more',(tree:unknown,generation:unknown)=>{
        if(typeof generation!=='number'||!Number.isSafeInteger(generation))return;
        if(tree==='library')return this.library.more(generation);
        if(tree==='research')return this.research.more(generation);
      }),
    );
    context.subscriptions.push(this);
  }
  private refresh(){this.library.reset();this.research.reset();}
  private async search(){
    if(!this.client||this.client.isClosed)return;
    const q=await vscode.window.showInputBox({title:'Search Literature',prompt:'Title or metadata',value:this.library.query,validateInput:v=>Buffer.byteLength(v,'utf8')>2048?'Search is too long':undefined});
    if(q===undefined||this.disposed)return;
    this.library.query=q.trim(); this.library.reset();
  }
  private async pick(label:string,file:boolean):Promise<string|undefined>{
    const files=await vscode.window.showOpenDialog({title:label,canSelectFiles:file,canSelectFolders:!file,canSelectMany:false,openLabel:'Select'});
    const uri=files?.[0];if(!uri)return undefined;
    // Native RPC does not connect to remote extension hosts or virtual FS.
    if(uri.scheme!=='file'||uri.authority)throw new RpcProblem('Choose a local filesystem path');
    return uri.fsPath;
  }
  private async connect(writer:boolean){
    if(this.active||this.disposed)return;
    if(this.client&&!this.client.isClosed)throw new RpcProblem('Disconnect before choosing a different library');
    if(!vscode.workspace.isTrusted)throw new RpcProblem('Trust this workspace before connecting');
    const folders=currentWorkspace(vscode.workspace.workspaceFolders??[],vscode.env.remoteName);
    if(vscode.env.remoteName||folders.some(f=>f.location!=='local'))throw new RpcProblem('Remote and virtual workspaces are not supported by this local RPC version');
    this.active=true;
    const controller=new AbortController();this.connectAbort=controller;
    try{
      const executable=await this.pick('Select litshopd executable',true);if(!executable||controller.signal.aborted)return;
      const library=await this.pick('Select Litshop library',false);if(!library||controller.signal.aborted)return;
      const researchChoice=await vscode.window.showQuickPick(['Select Research Root','Skip'],{title:'Research (optional)'});
      if(researchChoice===undefined||controller.signal.aborted)return;
      let researchBase:string|undefined;
      if(researchChoice==='Select Research Root'){
        researchBase=await this.pick('Select Litshop research root',false);
        if(!researchBase||controller.signal.aborted)return;
      }
      const scope:Scope=await canonicalScope({executable,library,researchBase,...(writer?{metadataWrites:true as const}:{})});
      const action=writer?'Enable metadata writer':'Connect';
      const review=await vscode.window.showInformationMessage(writer?'Connect with metadata write access?':'Connect to Litshop?',{modal:true,detail:
        `Executable: ${scope.executable}\nLibrary (${writer?'metadata writer':'read-only'}): ${scope.library}\nResearch (read-only): ${scope.researchBase??'Not selected'}\n\n${writer?'Each creation or edit requires an exact separate review and Commit. No delete, attachment, or workspace write permission is granted.':'Starts one private local read-only daemon.'} No login, network, or Agent execution is granted.`},action);
      if(review!==action||controller.signal.aborted||this.disposed)return;
      const commandIds=await vscode.commands.getCommands(true);
      const host=hostProbe(commandIds,typeof vscode.window.showTextDocument==='function');
      const client=await vscode.window.withProgress({location:vscode.ProgressLocation.Notification,title:'Connecting to Litshop',cancellable:true},async(_p,token)=>{
        const subscription=token.onCancellationRequested(()=>controller.abort());
        if(token.isCancellationRequested)controller.abort();
        try{ return await ApplicationClient.connect(scope,host,controller.signal); }finally{subscription.dispose();}
      });
      if(controller.signal.aborted||this.disposed){await client.dispose();return;}
      this.client=client;this.scope=scope;this.library.query='';this.refresh();
      if(client.canWrite){this.scheduleEvents(client);if(!this.ledger.valid)this.warnLedger();}
      client.onClose(()=>{
        if(this.client!==client||this.disposed)return;
        this.client=undefined;this.scope=undefined;this.stopEvents(); this.refresh();
        void vscode.commands.executeCommand('setContext','litshop.writer',false);
        void vscode.commands.executeCommand('setContext','litshop.connected',false);
        void vscode.window.showWarningMessage('Litshop disconnected. Connect again to resume.');
      });
      await vscode.commands.executeCommand('setContext','litshop.connected',true);
      await vscode.commands.executeCommand('setContext','litshop.writer',client.canWrite);
      await this.pendingContext();
      if(this.client!==client||client.isClosed){await vscode.commands.executeCommand('setContext','litshop.connected',false);await vscode.commands.executeCommand('setContext','litshop.writer',false);}
    }finally{
      this.active=false;if(this.connectAbort===controller)this.connectAbort=undefined;
    }
  }
  private stopEvents(){if(this.eventTimer)clearTimeout(this.eventTimer);this.eventTimer=undefined;}
  private record(receipt:MutationReceipt){
    this.receipts.set(receipt.operationId,receipt);
    while(this.receipts.size>64)this.receipts.delete(this.receipts.keys().next().value!);
  }
  private scheduleEvents(client:ApplicationClient){
    this.stopEvents();
    const tick=async()=>{
      if(this.disposed||this.client!==client||!client.canWrite)return;
      try{
        if(!this.operationBusy){
          const page=await client.pollCommitted();
          if(this.client!==client||!client.canWrite)return;
          for(const event of page.events)if(event.receipt){
            this.record(event.receipt);
            if(this.scope&&this.ledger.valid){try{await this.ledger.observe(scopeFingerprint(this.scope),event.receipt);}catch{this.warnLedger();}}
          }
          if(page.resetRequired||page.events.length)this.library.reset();
        }
      }catch{
        if(this.client===client){
          this.library.reset();
          await client.dispose(); // no optimistic/replayed writes after unknown event state.
        }
      }finally{
        if(!this.disposed&&this.client===client&&client.canWrite)this.eventTimer=setTimeout(()=>{void tick();},3000);
      }
    };
    this.eventTimer=setTimeout(()=>{void tick();},1000);
  }
  private warnLedger(){
    if(this.ledgerWarningShown)return;
    this.ledgerWarningShown=true;
    void vscode.window.showWarningMessage('Litshop recovery record unavailable. Metadata commits require a durable recovery record; keep the operation ID for inspection.');
  }
  private async pendingContext(){
    await vscode.commands.executeCommand('setContext','litshop.pendingMutation',!!this.uncertain&&!!this.scope&&JSON.stringify(this.uncertain.scope)===JSON.stringify(this.scope));
  }
  private activeWriter(){
    if(!this.client?.canWrite||!this.scope||this.disposed)throw new RpcProblem('Connect with explicitly reviewed metadata write access first');
    if(this.operationBusy)throw new RpcProblem('A metadata review is already open');
    return {client:this.client,scope:this.scope};
  }
  private async mutate(row?:unknown){
    const {client,scope}=this.activeWriter();
    if(!this.ledger.valid)throw new RpcProblem('Recovery index is invalid; metadata commits are disabled');
    if(this.ledger.forScope(scopeFingerprint(scope)).some(unresolved)||this.uncertain&&scopeFingerprint(this.uncertain.scope)===scopeFingerprint(scope))throw new RpcProblem('Resolve an existing uncertain operation before creating another in this library');
    this.operationBusy=true;
    try{
      let detail:Awaited<ReturnType<ApplicationClient['get']>>|undefined;
      if(row!==undefined){
        const item=this.library.currentItem(row);
        if(!item)throw new RpcProblem('Choose a current literature item');
        detail=await client.get(item.id);
        if(!detail.summary||detail.summary.id!==item.id||detail.summary.revision!==item.revision||!detail.editable){
          this.library.reset();throw new RpcProblem('Item changed; refresh before editing');
        }
      }
      const after=await editMetadata(detail?.editable,detail?'Edit Metadata':'New Literature');
      if(!after||this.client!==client||!client.canWrite)return;
      const operation=detail?editOperation(detail,after):createOperation(after);
      await this.reviewAndCommit(client,scope,operation);
    }finally{this.operationBusy=false;await this.pendingContext();}
  }
  private async reviewAndCommit(client:ApplicationClient,scope:Scope,operation:MutationOperation){
    let review:MutationReview|undefined;
    let commitStarted=false;
    try{
      review=await client.review(operation);
      if(this.client!==client||!client.canWrite)return;
      if(review.existing){await this.applyReceipt(review.existing,scope,operation);return;}
      await this.reviewDocs.open(review);
      if(this.client!==client||!client.canWrite)return;
      // Nonmodal first: the virtual document remains inspectable while owner decides.
      const choice=await vscode.window.showInformationMessage('Inspect the read-only exact metadata review.','Review Commit','Cancel');
      if(choice!=='Review Commit'||this.client!==client||!client.canWrite)return;
      const confirm=await vscode.window.showWarningMessage('Commit this exact metadata review?',{modal:true,detail:
        `Operation: ${review.operationId}\n${review.itemId?'Item: '+review.itemId+' · r'+review.expectedRevision:'New literature item'}\nReview SHA-256: ${review.reviewSha256}\nOnly the typed fields shown in the read-only review are changed.`},'Commit');
      if(confirm!=='Commit'||this.client!==client||!client.canWrite)return;
      // Only here, following two explicit owner actions, can commit be dispatched.
      // The local index is intentionally minimal and must be durably stored before transport.
      try{await this.ledger.dispatch({operationId:operation.operationId,scopeFingerprint:scopeFingerprint(scope),requestSha256:proposalFingerprint(operation),reviewSha256:review.reviewSha256});}
      catch{throw new RpcProblem("Recovery record could not be saved; no Commit was sent.");}
      this.uncertain={scope,operation};
      if(this.client!==client||!client.canWrite)return;
      commitStarted=true;
      const receipt=await client.commit(review);
      await this.applyReceipt(receipt,scope,operation);
    }catch(e){
      // A rejected review is not a write. A transport failure after commit is unknown.
      if(commitStarted){this.uncertain={scope,operation};this.library.reset();}
      throw e;
    }finally{
      if(review&&!review.existing&&!commitStarted&&client.canWrite){
        try{await client.cancelReview(review);}catch{await client.dispose();}
      }
    }
  }
  private async applyReceipt(receipt:MutationReceipt,scope:Scope,operation:MutationOperation){
    this.record(receipt);
    if(this.ledger.valid){try{await this.ledger.observe(scopeFingerprint(scope),receipt);}catch{this.warnLedger();}}
    this.uncertain=uncertainReceipt(receipt)?{scope,operation}:undefined;
    this.library.reset();
    if(this.uncertain)void vscode.window.showWarningMessage(receiptLabel(receipt));
    else void vscode.window.showInformationMessage(receiptLabel(receipt));
  }
  private async reconcile(){
    const {client,scope}=this.activeWriter(),pending=this.uncertain;
    if(!pending||JSON.stringify(scope)!==JSON.stringify(pending.scope))throw new RpcProblem('Reconnect to the original reviewed library to reconcile this operation');
    const selected=await vscode.window.showInformationMessage('Re-review the same retained operation?',{modal:true,detail:pending.operation.operationId+'\nOnly the prior operation ID and original exact metadata are submitted. Any new Commit is separately confirmed.'},'Review');
    if(selected!=='Review'||this.client!==client)return;
    this.operationBusy=true;
    try{await this.reviewAndCommit(client,scope,pending.operation);}
    finally{this.operationBusy=false;await this.pendingContext();}
  }
  private async revoke(){
    const {client}=this.activeWriter();
    const confirm=await vscode.window.showInformationMessage('Disable metadata writes?',{modal:true},'Revoke');
    if(confirm!=='Revoke'||this.client!==client)return;
    this.operationBusy=true;
    try{this.stopEvents();await client.revokeWriter();}
    finally{this.operationBusy=false;await vscode.commands.executeCommand('setContext','litshop.writer',false);this.library.reset();}
  }
  async disconnect(){
    this.connectAbort?.abort();
    const c=this.client;this.client=undefined;this.scope=undefined;this.stopEvents();this.library.query='';this.refresh();
    await vscode.commands.executeCommand('setContext','litshop.writer',false);
    await this.pendingContext();
    await vscode.commands.executeCommand('setContext','litshop.connected',false);
    await c?.dispose();
  }
  dispose(){
    if(this.disposed)return;this.disposed=true;
    void this.disconnect();
    this.disposables.forEach(d=>d.dispose());this.disposables=[];
  }
}
let workbench:Workbench|undefined;
export async function activate(context:vscode.ExtensionContext){
  await vscode.commands.executeCommand('setContext','litshop.connected',false);
  await vscode.commands.executeCommand('setContext','litshop.writer',false);
  await vscode.commands.executeCommand('setContext','litshop.pendingMutation',false);
  workbench=new Workbench(context);
}
export async function deactivate(){
  if(workbench){await workbench.disconnect();workbench.dispose();workbench=undefined;}
}
