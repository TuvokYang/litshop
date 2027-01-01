/** Opt-in actual wire-to-render-model acceptance. A Rust fixture retains the
 * real local scheduler/library and exact protobuf daemon through each call. */
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { ApplicationClient,canonicalScope } from '../src/rpc';
import { hostProbe } from '../src/host';
import { ResearchProgressModel } from '../src/research_progress_model';
import { decodeHostMessage,taskDisplayTitle } from '../../../ui/webview/src/contracts';
import { projectBoardProjection } from '../../../ui/webview/src/research-board-shell';
const names=['DAEMON','LIBRARY','BASE','ARCHIVE','PROJECT','GENERATION','TASK','AUTHORED','EXPECTED','FRESH'] as const;
const env=(key:typeof names[number])=>process.env['LITSHOP_TEST_PERMANENT_TITLE_'+key];
const enabled=names.some(k=>env(k)!==undefined);
test('actual permanent task title reaches board and selected task independently of current overview',{skip:!enabled},async()=>{
  for(const name of names)assert(env(name),`Incomplete permanent title fixture ${name}`);
  const expected=env('EXPECTED')!,authored=env('AUTHORED')!,task=env('TASK')!,projectId=env('PROJECT')!,generation=env('GENERATION')!;
  const fresh=env('FRESH');assert(fresh==='1'||fresh==='0');
  const scope=await canonicalScope({executable:env('DAEMON')!,library:env('LIBRARY')!,researchBase:env('BASE')!,progressArchiveBase:env('ARCHIVE')!});
  const client=await ApplicationClient.connect(scope,hostProbe(['vscode.open'],true));const model=new ResearchProgressModel();
  try{
    assert(client.canReadProgress&&!client.canWrite);
    const page=await client.studies();const project=page.projects.find(p=>p.id===projectId);assert(project);
    assert.equal(project.generation.toString(),generation);
    const snapshot=await model.selectProject(client,project);assert(snapshot?.progress?.tasks);
    assert(decodeHostMessage({version:1,type:'research.snapshot',snapshot}));
    const row=snapshot.progress.tasks.find(r=>r.id===task);assert(row);
    assert.equal(row.title,authored);assert.equal(row.permanentTitle,expected);assert.equal(Boolean(row.committedSummary),fresh==='1');
    assert.equal(taskDisplayTitle(row.title,row.permanentTitle),expected);
    const board=projectBoardProjection({id:project.id,name:project.name,generation},snapshot);assert(board);
    const node=board.nodes.find(n=>n.task?.id===task);assert(node);assert.equal(node.title,expected);assert(!node.title.includes(task));
    const selected=await model.selectTask(projectId,snapshot.revision,task);assert(selected?.progress);
    assert(decodeHostMessage({version:1,type:'research.snapshot',snapshot:selected}));
    assert.equal(selected.taskTitle,authored);assert.equal(selected.progress.permanentTitle,expected);
    assert.equal(Boolean(selected.progress.committedSummary),fresh==='1');assert.equal(taskDisplayTitle(selected.taskTitle,selected.progress.permanentTitle),expected);
    assert(!selected.canSend&&!selected.canStop&&!selected.canAttach);
  }finally{await model.clear();await client.dispose();}
});
