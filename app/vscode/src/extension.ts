import * as vscode from 'vscode';
import {
  ApplicationClient, canonicalScope, canonicalRecoveryProposalDigest, createOperation, editOperation, type MutationOperation, type RecoveryTarget, type Scope, RpcProblem, RecoveryState, RecoveryAction,
} from './rpc';
import { currentWorkspace, hostProbe } from './host';
import { editMetadata, editMetadataField, receiptLabel, ReviewDocuments, uncertainReceipt, recoveryActionLabel, recoveryStateLabel } from './metadata_ui';
import { RecoveryLedger, LEDGER_KEY, scopeFingerprint, proposalFingerprint, unresolved, type LedgerEntry } from './recovery_ledger';
import {SharedResearchViewProvider} from './research_webview';
import {NativeAgentSettingsPanel} from './agent_settings_panel';
import {NativeIndependentPanel} from './native_independent_panel';
import {QuickAssistantHistoryPanel} from './quick_assistant_history_panel';
import {NativeResearchPanel} from './native_research_panel';
import {NativeInboundMcpCommand} from './inbound_mcp_command';
import {SharedLibraryInspectorProvider} from './library_inspector_webview';
import {librarySnapshot,type FieldReview} from './library_inspector_model';
import {matchLibraryIntent} from '../../../ui/webview/src/library-contracts';
import { create } from '@bufbuild/protobuf';
import { ItemDetailSchema, type ItemCursor, type SealedResultCursor, type ItemSummary, type ResearchSummary, type MutationReceipt, type MutationReview, type RecoveryReview, type RecoveryStatus } from '../../../crates/litshop-rpc/proto/generated/ts/litshop/application/v1/application_pb';

type Row =
  | {kind:'item'; item:ItemSummary; generation:number; sealed?:true}
  | {kind:'sealed-results';generation:number}
  | {kind:'study'; study:ResearchSummary; generation:number}
  | {kind:'more'; tree:'library'|'research'|'sealed-results'; generation:number}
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
  private resultRows:Row[]=[];private resultCursor?:SealedResultCursor;private resultsLoaded=false;private resultsLoading?:Promise<void>;
  query='';
  constructor(readonly kind:'library'|'research',private readonly client:()=>ApplicationClient|undefined,private readonly report:(message:string)=>void){}
  reset() {
    this.generation++; this.rows=[];this.cursor=undefined;this.loaded=false;this.loading=undefined;this.details.clear();this.resultRows=[];this.resultCursor=undefined;this.resultsLoaded=false;this.resultsLoading=undefined;
    this.change.fire(undefined);
  }
  dispose(){ this.generation++;this.change.dispose();this.details.clear(); }
  async getChildren(element?:Row):Promise<Row[]> {
    const c=this.client();
    if (!c || c.isClosed) return [];
    if(element?.kind==='sealed-results'){
      if(this.kind!=='library'||element.generation!==this.generation||!c.canReadSealedResults)return [];
      if(!this.resultsLoaded)await this.resultPage();
      return [...this.resultRows,...(this.resultCursor?[{kind:'more',tree:'sealed-results',generation:this.generation} as Row]:[])];
    }
    if (element) {
      if(element.kind!=='item' ||element.generation!==this.generation) return [];
      if(this.kind!=='library')return [];
      const detailKey=(element.sealed?'sealed:':'ordinary:')+element.item.id;let detail=this.details.get(detailKey);
      if(!detail){
        const generation=this.generation;
        detail=c.get(element.item.id).then(item=>{
          if(this.generation!==generation||c!==this.client()||c.isClosed)return [];
          if(item.summary?.id!==element.item.id||item.summary.revision!==element.item.revision||element.sealed&&!item.researchResult)throw new RpcProblem('Selected item changed; refresh the literature tree');
          const data:Row[]=[];
          for (const [name,value] of [
            ['Authors',item.creators.join('; ')],['DOI',item.doi?.value],['Date',item.date?.value],
            ['Publication',item.publication?.value],['Type',item.itemType?.value],
          ] as const) if(value) data.push(field(name,safeLabel(value)));
          data.push(field('Attachments',String(item.attachments)),field('Notes',String(item.notes)),field('Annotations',String(item.annotations)));
          return data;
        }).catch(e=>{
          if(this.generation===generation&&c===this.client()){this.report(userError(e));this.details.delete(detailKey);}
          return [];
        });
        // Bound detail repository across expansion and long paging sessions.
        if(this.details.size>=128)this.details.clear();
        this.details.set(detailKey,detail);
      }
      return detail;
    }
    if (this.kind==='research'&&!c.capabilities.researchRead)return [field('No research root selected')];
    if(!this.loaded) await this.page();
    return [...(this.kind==='library'&&c.canReadSealedResults?[{kind:'sealed-results',generation:this.generation} as Row]:[]),...this.rows,...(this.cursor!==undefined?[{kind:'more',tree:this.kind,generation:this.generation} as Row]:[])];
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
  private resultPage():Promise<void>{
    if(this.resultsLoading)return this.resultsLoading;
    const c=this.client(),generation=this.generation;
    if(this.kind!=='library'||!c?.canReadSealedResults)return Promise.resolve();
    const work=async()=>{
      try{
        const p=await c.sealedResults(this.resultCursor);
        if(generation!==this.generation||c!==this.client()||c.isClosed)return;
        if(p.items.some(i=>this.resultRows.some(r=>r.kind==='item'&&r.item.id===i.id)))throw new RpcProblem('Sealed result page changed; refresh library');
        // Replace one bounded page, the same semantics as the browser.
        // No accumulated item ceiling can hide later verified results.
        this.resultRows=p.items.map(item=>({kind:'item',item,generation,sealed:true} as Row));
        if(!p.items.length)this.resultRows.push(field(vscode.env.language.startsWith('zh')?'本页无已核验成果':'No verified results on this page'));
        if(p.unverified)this.resultRows.push(field(vscode.env.language.startsWith('zh')?'本页存在未核验成果':'Unverified result candidates',String(p.unverified)));
        this.resultCursor=p.next;this.resultsLoaded=true;
      }catch(e){if(generation===this.generation&&c===this.client()){this.resultRows=[];this.resultCursor=undefined;this.resultsLoaded=true;this.resultRows.push(field(vscode.env.language.startsWith('zh')?'成果列表不可用，请刷新文献库':'Result list unavailable; refresh library'));this.report(userError(e));}}
    };
    this.resultsLoading=work().finally(()=>{if(generation===this.generation)this.resultsLoading=undefined});return this.resultsLoading;
  }
  isResultItem(candidate:unknown){return this.resultRows.some(row=>row===candidate&&row.kind==='item'&&row.sealed&&row.generation===this.generation)}
  async moreResults(generation:number){if(generation!==this.generation||!this.resultCursor)return;await this.resultPage();if(generation===this.generation)this.change.fire(undefined)}
  currentItem(candidate:unknown):ItemSummary|undefined{
    return [...this.rows,...this.resultRows].find((row):row is Extract<Row,{kind:'item'}>=>row===candidate&&row.kind==='item'&&row.generation===this.generation)?.item;
  }
  currentStudy(candidate:unknown):ResearchSummary|undefined{
    return this.rows.find((row):row is Extract<Row,{kind:'study'}>=>row===candidate&&row.kind==='study'&&row.generation===this.generation)?.study;
  }
  async more(generation:number){
    if(generation!==this.generation||this.cursor===undefined)return;
    await this.page(); if(generation===this.generation)this.change.fire(undefined);
  }
  getTreeItem(row:Row):vscode.TreeItem{
    if(row.kind==='sealed-results'){const root=new vscode.TreeItem(vscode.env.language.startsWith('zh')?'研究成果':'Research results',vscode.TreeItemCollapsibleState.Collapsed);root.id='library:sealed-results';root.iconPath=new vscode.ThemeIcon('beaker');return root}
    if(row.kind==='item'){
      const item=new vscode.TreeItem(safeLabel(row.item.title)||'Untitled',vscode.TreeItemCollapsibleState.Collapsed);
      item.id=(row.sealed?'sealed-result:':'literature:')+row.item.id;item.contextValue=row.sealed?'litshop.sealedResult':'litshop.item';item.iconPath=new vscode.ThemeIcon('book');item.description=`r${row.item.revision}`;
      item.command={command:'litshop.openLibraryInspector',title:'Open literature details',arguments:[row]};
      return item;
    }
    if(row.kind==='study'){
      const item=new vscode.TreeItem(safeLabel(row.study.name)||'Untitled');
      item.id=`research:${row.study.id}`;item.contextValue='litshop.study';item.iconPath=new vscode.ThemeIcon('folder-library');item.description=`${row.study.references} refs`;
      if(this.client()?.canReadProgress)item.command={command:'litshop.openResearchProgress',title:'Open research progress',arguments:[row]};
      return item;
    }
    if(row.kind==='more'){
      const label=row.tree==='sealed-results'?(vscode.env.language.startsWith('zh')?'下一页':'Next page'):'Load More';
      const item=new vscode.TreeItem(label);item.iconPath=new vscode.ThemeIcon('chevron-down');
      item.command={command:'litshop.more',title:label,arguments:[row.tree,row.generation]};return item;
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
  private sharedResearch:SharedResearchViewProvider;
  private nativeAgentSettings:NativeAgentSettingsPanel;
  private nativeIndependent:NativeIndependentPanel;
  private quickAssistantHistory:QuickAssistantHistoryPanel;
  private nativeResearch:NativeResearchPanel;
  private nativeInboundMcp=new NativeInboundMcpCommand();
  private libraryInspector:SharedLibraryInspectorProvider;
  private disposables:vscode.Disposable[]=[];
  constructor(context:vscode.ExtensionContext){
    // VS Code extension-scoped local state; this key is never registered for settings sync.
    this.ledger=new RecoveryLedger({read:()=>context.globalState.get(LEDGER_KEY),write:state=>Promise.resolve(context.globalState.update(LEDGER_KEY,state))});
    const report=(message:string)=>void vscode.window.showErrorMessage(message);
    this.library=new ReadTree('library',()=>this.client,report);
    this.research=new ReadTree('research',()=>this.client,report);
    const libView=vscode.window.createTreeView('litshop.library',{treeDataProvider:this.library});
    const studyView=vscode.window.createTreeView('litshop.research',{treeDataProvider:this.research});
    this.sharedResearch=new SharedResearchViewProvider(context.extensionUri,()=>this.client);
    this.nativeAgentSettings=new NativeAgentSettingsPanel(context.extensionUri,configRoot=>this.nativeResearch.readOwnerRuleLayers(configRoot));
    this.nativeIndependent=new NativeIndependentPanel(context.extensionUri);
    this.quickAssistantHistory=new QuickAssistantHistoryPanel(context.extensionUri);
    this.nativeResearch=new NativeResearchPanel(context.extensionUri,async(project,receipt)=>{
      if(!await this.sharedResearch.openArchivedReplacement(project,receipt))return false;
      await vscode.commands.executeCommand(SharedResearchViewProvider.viewId+'.focus');return true;
    },()=>this.nativeAgentSettings.invalidateScopedRules());
    // The bridge and its document-local request counters have one lifespan.
    // Collapsing the two small inspectors must not restart their scripts while
    // retaining the same host bridge and its exact replay fence.
    const sharedView=vscode.window.registerWebviewViewProvider(SharedResearchViewProvider.viewId,this.sharedResearch,{webviewOptions:{retainContextWhenHidden:true}});
    this.libraryInspector=new SharedLibraryInspectorProvider(context.extensionUri,()=>this.client,()=>this.mayReviewMetadata(),(command,revision)=>this.inspectFieldReview(command,revision));
    const inspector=vscode.window.registerWebviewViewProvider(SharedLibraryInspectorProvider.viewId,this.libraryInspector,{webviewOptions:{retainContextWhenHidden:true}});
    this.disposables.push(this.library,this.research,libView,studyView,this.reviewDocs,sharedView,this.sharedResearch,inspector,this.libraryInspector,this.nativeAgentSettings,this.nativeInboundMcp,this.nativeIndependent,this.nativeResearch,this.quickAssistantHistory);
    const handle=(func:()=>unknown)=>()=>Promise.resolve().then(func).catch(e=>report(userError(e)));
    this.disposables.push(
      vscode.commands.registerCommand('litshop.connect',handle(()=>this.connect(false))),
      vscode.commands.registerCommand('litshop.connectWriter',handle(()=>this.connect(true))),
      vscode.commands.registerCommand('litshop.openAgentSettings',handle(()=>this.nativeAgentSettings.open(this.client&&!this.client.isClosed?this.scope:undefined))),
      vscode.commands.registerCommand('litshop.openIndependentChat',handle(()=>this.nativeIndependent.open(this.client&&!this.client.isClosed?this.scope:undefined))),
      vscode.commands.registerCommand('litshop.openQuickAssistantHistory',handle(()=>this.quickAssistantHistory.open(this.client&&!this.client.isClosed?this.scope:undefined))),
      vscode.commands.registerCommand('litshop.openInboundMcp',handle(()=>this.nativeInboundMcp.open(this.client&&!this.client.isClosed?this.scope:undefined))),
      vscode.commands.registerCommand('litshop.stopInboundMcp',handle(()=>this.nativeInboundMcp.close())),
      vscode.commands.registerCommand('litshop.createItem',handle(()=>this.mutate())),
      vscode.commands.registerCommand('litshop.editItem',(row:unknown)=>row===undefined?report('Choose a current literature item'):this.mutate(row).catch(e=>report(userError(e)))),
      vscode.commands.registerCommand('litshop.revokeWriter',handle(()=>this.revoke())),
      vscode.commands.registerCommand('litshop.reconcileMutation',handle(()=>this.reconcile())),
      vscode.commands.registerCommand('litshop.openResearchProgress',(row:unknown)=>this.openResearchProgress(row).catch(e=>report(userError(e)))),
      vscode.commands.registerCommand('litshop.openNativeResearch',(row:unknown)=>this.nativeResearch.open(this.scope,this.research.currentStudy(row),this.client).catch(e=>report(userError(e)))),
      vscode.commands.registerCommand('litshop.submitOriginalEvidence',()=>this.nativeResearch.submitOriginalEvidence()),
      vscode.commands.registerCommand('litshop.openLibraryInspector',(row:unknown)=>this.openLibraryInspector(row).catch(e=>report(userError(e)))),
      vscode.commands.registerCommand('litshop.disconnect',handle(()=>this.disconnect())),
      vscode.commands.registerCommand('litshop.refresh',handle(()=>this.refresh())),
      vscode.commands.registerCommand('litshop.search',handle(()=>this.search())),
      vscode.commands.registerCommand('litshop.more',(tree:unknown,generation:unknown)=>{
        if(typeof generation!=='number'||!Number.isSafeInteger(generation))return;
        if(tree==='library')return this.library.more(generation);
        if(tree==='research')return this.research.more(generation);
        if(tree==='sealed-results')return this.library.moreResults(generation);
      }),
    );
    context.subscriptions.push(this);
  }
  private refresh(){this.library.reset();this.research.reset();this.sharedResearch.reset();void this.libraryInspector.refresh();}
  private mayReviewMetadata(){
    return !!this.client?.canWrite&&!!this.scope&&!this.operationBusy&&this.ledger.valid&&!this.ledger.forScope(scopeFingerprint(this.scope)).some(unresolved);
  }
  private async openLibraryInspector(row:unknown){
    const item=this.library.currentItem(row);
    if(!item||!this.client||this.client.isClosed)throw new RpcProblem('Choose a current literature item');
    void vscode.commands.executeCommand(SharedLibraryInspectorProvider.viewId+".focus");
    await this.libraryInspector.select(item,this.library.isResultItem(row));
  }
  private async inspectFieldReview(command:FieldReview,viewRevision:number){
    const {client,scope}=this.activeWriter();
    if(!this.mayReviewMetadata()||!this.libraryInspector.matches(client,command,viewRevision))throw new RpcProblem('Metadata item or review scope changed');
    this.operationBusy=true;
    try{
      // Presentation-bound intent is not a grant. Re-get exact typed metadata
      // from the same writer and check both full manifest digest and revision.
      const detail=await client.get(command.itemId);
      if(detail.summary?.id!==command.itemId||detail.summary.revision.toString()!==command.expectedRevision||
         detail.manifestSha256!==command.expectedManifestSha256||!detail.editable)throw new RpcProblem('Item changed; inspect its fresh metadata first');
      const exact=librarySnapshot(detail,viewRevision,this.libraryInspector.locale,true,true);
      if(!matchLibraryIntent(exact,{version:1,type:'library.intent',expectedViewRevision:viewRevision,requestId:'native-recheck',command}))throw new RpcProblem('Metadata field availability changed');
      const after=await editMetadataField(detail.editable,command.field,command.action);
      if(!after||this.client!==client||!client.canWrite||!this.libraryInspector.matches(client,command,viewRevision))return;
      await this.reviewAndCommit(client,scope,editOperation(detail,after));
    }finally{this.operationBusy=false;await this.pendingContext();await this.libraryInspector.refresh();}
  }
  private async openResearchProgress(row:unknown){
    const project=this.research.currentStudy(row);
    if(!project||!this.client?.canReadProgress)throw new RpcProblem("Choose a current research project with progress read capability");
    void vscode.commands.executeCommand(SharedResearchViewProvider.viewId+".focus");
    await this.sharedResearch.selectProject(project);
  }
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
      let progressArchiveBase:string|undefined;
      if(researchBase){
        const archiveChoice=await vscode.window.showQuickPick(['Select reviewed history archive','Skip'],{title:'Recorded research history (optional)'});
        if(archiveChoice===undefined||controller.signal.aborted)return;
        if(archiveChoice==='Select reviewed history archive'){progressArchiveBase=await this.pick('Select Litshop recorded research archive',false);if(!progressArchiveBase||controller.signal.aborted)return;}
      }
      const scope:Scope=await canonicalScope({executable,library,researchBase,...(progressArchiveBase?{progressArchiveBase}:{}),...(writer?{metadataWrites:true as const}:{})});
      const action=writer?'Enable metadata writer':'Connect';
      const review=await vscode.window.showInformationMessage(writer?'Connect with metadata write access?':'Connect to Litshop?',{modal:true,detail:
        `Executable: ${scope.executable}\nLibrary (${writer?'metadata writer':'read-only'}): ${scope.library}\nResearch (read-only): ${scope.researchBase??'Not selected'}\nHistory archive (read-only): ${scope.progressArchiveBase??'Not selected'}\n\n${writer?'Each creation or edit requires an exact separate review and Commit. No delete, attachment, or workspace write permission is granted.':'Starts one private local read-only daemon.'} No login, network, or Agent execution is granted.`},action);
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
        this.nativeAgentSettings.close();void this.nativeIndependent.close();void this.quickAssistantHistory.close();void this.nativeResearch.close();void this.nativeInboundMcp.close();this.client=undefined;this.scope=undefined;this.stopEvents(); this.refresh();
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
          if(page.resetRequired||page.events.length){this.library.reset();void this.libraryInspector.refresh();}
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
    const pending=!!this.scope&&this.ledger.valid&&this.ledger.forScope(scopeFingerprint(this.scope)).some(unresolved);
    await vscode.commands.executeCommand('setContext','litshop.pendingMutation',pending);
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
        if(this.library.isResultItem(row))throw new RpcProblem('Sealed research results are read-only');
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
    }finally{this.operationBusy=false;await this.pendingContext();void this.libraryInspector.refresh();}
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
    this.library.reset();void this.libraryInspector.refresh();
    if(this.uncertain)void vscode.window.showWarningMessage(receiptLabel(receipt));
    else void vscode.window.showInformationMessage(receiptLabel(receipt));
  }
  private async reenterOriginal(entry:LedgerEntry,scope:Scope):Promise<MutationOperation|undefined>{
    const retained=this.uncertain;
    const matches=retained&&this.ledger.matchesProposal(entry,scope,retained.operation);
    const options=['Re-enter original creation','Re-enter original edit',...(matches?['Use retained exact proposal']:[]),'Cancel'];
    const choice=await vscode.window.showQuickPick(options,{title:'Original proposal required',placeHolder:'Nothing is sent unless the exact retained digest matches'});
    if(!choice||choice==='Cancel')return undefined;
    let op:MutationOperation|undefined;
    if(choice==='Use retained exact proposal'&&matches&&retained)op=retained.operation;
    else if(choice==='Re-enter original creation'){
      const after=await editMetadata(undefined,'Re-enter exact original creation');
      if(after)op={kind:'create',operationId:entry.operationId,after};
    }else if(choice==='Re-enter original edit'){
      const id=await vscode.window.showInputBox({title:'Original item UUID',validateInput:v=>/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/.test(v)?undefined:'Enter the exact UUID'});
      if(!id)return undefined;
      const revision=await vscode.window.showInputBox({title:'Original expected revision',validateInput:v=>/^[1-9][0-9]{0,19}$/.test(v)&&BigInt(v)<=18446744073709551615n?undefined:'Enter exact original revision'});
      if(!revision)return undefined;
      const manifestSha256=await vscode.window.showInputBox({title:'Original expected manifest SHA-256',validateInput:v=>/^[0-9a-f]{64}$/.test(v)?undefined:'Enter the exact original digest'});
      if(!manifestSha256)return undefined;
      const after=await editMetadata(undefined,'Re-enter exact original after metadata');
      if(after)op={kind:'edit',operationId:entry.operationId,detail:create(ItemDetailSchema,{summary:{id,revision:BigInt(revision)},manifestSha256}),after};
    }
    if(!op)return undefined;
    if(!this.ledger.matchesProposal(entry,scope,op)||canonicalRecoveryProposalDigest(op)!==entry.reviewSha256)throw new RpcProblem('Original proposal does not match the retained digests. Nothing was submitted.');
    return op;
  }
  private async inspectAndRecover(client:ApplicationClient,scope:Scope,record:LedgerEntry){
    const fingerprint=scopeFingerprint(scope);
    if(record.scopeFingerprint!==fingerprint||!this.ledger.find(record.operationId,fingerprint))throw new RpcProblem('Reconnect to the original exact reviewed scope');
    let target:RecoveryTarget={operationId:record.operationId,reviewSha256:record.reviewSha256};
    let status=await client.inspectRecovery(target);
    if(this.client!==client||!client.canRecover)return;
    await this.reviewDocs.openRecovery(status,false);
    if(status.requiresOriginalProposal){
      const request=await vscode.window.showInformationMessage('The native journal cannot reconstruct the exact original proposal.','Enter exact proposal','Cancel');
      if(request!=='Enter exact proposal'||this.client!==client)return;
      const original=await this.reenterOriginal(record,scope);
      if(!original||this.client!==client||!client.canRecover)return;
      target={...target,original};
      status=await client.inspectRecovery(target);
      if(this.client!==client||!client.canRecover)return;
      await this.reviewDocs.openRecovery(status,false);
    }
    if(status.action!==RecoveryAction.NONE){
      record=await this.ledger.noteActionable(record,status.stateSha256);
    }
    if(status.existing&&status.action===RecoveryAction.NONE){
      try{await this.ledger.observe(fingerprint,status.existing,Date.now(),true);}catch{this.warnLedger();}
      this.record(status.existing);this.library.reset();
      if(!uncertainReceipt(status.existing)&&this.uncertain?.operation.operationId===record.operationId)this.uncertain=undefined;
    }
    if(status.action===RecoveryAction.NONE){
      if(status.state===RecoveryState.NO_JOURNAL&&unresolved(record)){
        const choice=await vscode.window.showInformationMessage('No native journal was found. No mutation is authorized.','Mark inspected','Keep unresolved');
        if(choice==='Mark inspected'&&this.client===client&&client.canRecover){
          await this.ledger.acknowledgeNoJournal(record,status.stateSha256);
          if(this.uncertain?.operation.operationId===record.operationId)this.uncertain=undefined;
          void vscode.window.showInformationMessage('Marked inspected; no successful commit was verified.');
        }
      }else void vscode.window.showInformationMessage(recoveryStateLabel(status.state)+'. '+recoveryActionLabel(status.action)+'.');
      return;
    }
    if(!unresolved(record))throw new RpcProblem('The retained record has no authorized recovery action');
    const requested=await vscode.window.showInformationMessage('Inspect the exact native state and recovery action.','Review recovery','Cancel');
    if(requested!=='Review recovery'||this.client!==client||!client.canRecover)return;
    let reviewed:RecoveryReview|undefined;let started=false;
    try{
      reviewed=await client.reviewRecovery(target,status);
      if(!reviewed.status||this.client!==client||!client.canRecover)return;
      await this.reviewDocs.openRecovery(reviewed.status,true);
      const action=await vscode.window.showInformationMessage('Inspect the fresh read-only recovery review.','Review Commit','Cancel');
      if(action!=='Review Commit'||this.client!==client||!client.canRecover)return;
      const confirm=await vscode.window.showWarningMessage('Commit this exact native recovery action?',{modal:true,detail:
        `${recoveryActionLabel(reviewed.status.action)}\nOperation: ${record.operationId}\nNative state SHA-256: ${reviewed.status.stateSha256}\nNo other operation will be replayed.${reviewed.status.action===RecoveryAction.RESUME_CREATE?'\nOriginal publishing history is unknown. If previously published or damage is suspected, restore a backup instead.':''}`},'Commit recovery');
      if(confirm!=='Commit recovery'||this.client!==client||!client.canRecover)return;
      try{await this.ledger.recoveryDispatch(record,reviewed.status.stateSha256);}
      catch{throw new RpcProblem('Recovery state record could not be saved; no recovery Commit was sent.');}
      if(this.client!==client||!client.canRecover)return;
      started=true;
      const outcome=await client.commitRecovery(reviewed);
      if(outcome.status)await this.reviewDocs.openRecovery(outcome.status,false);
      const receipt=outcome.receipt??outcome.status?.existing;
      if(outcome.status&&outcome.status.action!==RecoveryAction.NONE){
        try{await this.ledger.noteActionable(record,outcome.status.stateSha256);}catch{this.warnLedger();}
      }
      if(receipt){
        this.record(receipt);
        try{await this.ledger.observe(fingerprint,receipt,Date.now(),outcome.status?.action===RecoveryAction.NONE);}catch{this.warnLedger();}
        if(outcome.status?.action===RecoveryAction.NONE&&!uncertainReceipt(receipt)&&this.uncertain?.operation.operationId===record.operationId)this.uncertain=undefined;
        const message=receiptLabel(receipt);
        if(uncertainReceipt(receipt)||outcome.status?.action!==RecoveryAction.NONE)void vscode.window.showWarningMessage(message+' · Inspect remaining recovery action.');
        else void vscode.window.showInformationMessage(message);
      }else{
        void vscode.window.showWarningMessage('Recovery returned an inspected state but no verified mutation receipt. Inspect again before taking another action.');
      }
      this.library.reset();
    }finally{
      if(reviewed&&!started&&client.canRecover)try{await client.cancelRecoveryReview(reviewed);}catch{await client.dispose();}
    }
  }
  private async reconcile(){
    const {client,scope}=this.activeWriter();
    if(!this.ledger.valid)throw new RpcProblem('Recovery index invalid; no recovery will be sent');
    const records=this.ledger.forScope(scopeFingerprint(scope));
    if(!records.length){
      const other=this.ledger.all().some(unresolved);
      void vscode.window.showInformationMessage(other?'No records in this exact scope. Reconnect the original reviewed library to inspect its records.':'No retained recovery records in this reviewed library.');
      return;
    }
    this.operationBusy=true;
    try{
      const options=[...records].sort((a,b)=>Number(unresolved(b))-Number(unresolved(a))||b.updatedAtMs-a.updatedAtMs).map(record=>({
        label:record.operationId,description:record.disposition,detail:'Review SHA-256: '+record.reviewSha256+' · '+new Date(record.updatedAtMs).toISOString(),record,
      }));
      const selected=await vscode.window.showQuickPick(options,{title:'Metadata recovery records',placeHolder:'Choose an operation in this exact reviewed library'});
      if(!selected||this.client!==client||!client.canWrite)return;
      if(!client.canRecover){
        // Old writer peers remain compatible; no unsupported request is sent.
        const pending=this.uncertain;
        if(pending&&unresolved(selected.record)&&this.ledger.matchesProposal(selected.record,scope,pending.operation)){
          const choice=await vscode.window.showInformationMessage('This daemon does not advertise native recovery. Explicitly re-review the same retained original operation?',{modal:true,detail:selected.record.operationId+'\nNo automatic Commit is sent.'},'Review original');
          if(choice==='Review original'&&this.client===client)await this.reviewAndCommit(client,scope,pending.operation);
        }else void vscode.window.showWarningMessage('This daemon does not advertise typed recovery. Upgrade it to inspect this retained operation; no replay was attempted.');
        return;
      }
      await this.inspectAndRecover(client,scope,selected.record);
    }finally{this.operationBusy=false;await this.pendingContext();void this.libraryInspector.refresh();}
  }
  private async revoke(){
    const {client}=this.activeWriter();
    const confirm=await vscode.window.showInformationMessage('Disable metadata writes?',{modal:true},'Revoke');
    if(confirm!=='Revoke'||this.client!==client)return;
    this.operationBusy=true;
    try{this.stopEvents();await client.revokeWriter();}
    finally{this.operationBusy=false;await vscode.commands.executeCommand('setContext','litshop.writer',false);this.library.reset();void this.libraryInspector.refresh();}
  }
  async disconnect(){
    this.connectAbort?.abort();this.nativeAgentSettings.close();const independentClosed=this.nativeIndependent.close();const quickHistoryClosed=this.quickAssistantHistory.close();const researchClosed=this.nativeResearch.close();const inboundClosed=this.nativeInboundMcp.close();
    const c=this.client;this.client=undefined;this.scope=undefined;this.stopEvents();this.library.query='';this.refresh();
    await vscode.commands.executeCommand('setContext','litshop.writer',false);
    await this.pendingContext();
    await vscode.commands.executeCommand('setContext','litshop.connected',false);
    await Promise.all([c?.dispose(),inboundClosed,independentClosed,researchClosed,quickHistoryClosed]);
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
