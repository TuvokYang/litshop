import {mountOwnedComponent,type OwnedAngularMount} from '../../shared/owner-mount/mount-owned-component';
import {ArchivedTaskArtifacts} from './archived-task-artifacts';
import {ArchivedTaskArtifactOwner,ARCHIVED_TASK_ARTIFACT_OWNER,type PrivateArchivedTaskPort} from './archived-task-owner';

/** Native entry only; a trusted verifier must inject the scoped port. There
 * is deliberately no default/browser provider or automatic archive lookup. */
export async function mountArchivedTaskArtifacts(element:HTMLElement,port:PrivateArchivedTaskPort):Promise<OwnedAngularMount<ArchivedTaskArtifacts>|undefined>{
 const owner=ArchivedTaskArtifactOwner.prepare(port);
 if(!owner)return;
 try{
  const mounted=await mountOwnedComponent(element,'lit-archived-task-artifacts',ArchivedTaskArtifacts,[{provide:ARCHIVED_TASK_ARTIFACT_OWNER,useValue:owner}]);
  mounted.onDestroy(()=>owner.dispose());
  if(!port.current()||owner.phase()==='retired'||owner.phase()==='unavailable'){mounted.destroy();return;}
  return mounted;
 }catch(error){owner.dispose('unavailable');throw error;}
}
export {ArchivedTaskArtifacts,ArchivedTaskArtifactOwner,ARCHIVED_TASK_ARTIFACT_OWNER};
export type {PrivateArchivedTaskPort};
export type {Request,Projection,SnapshotFrame,ClearFrame} from './archived-task-contract';
