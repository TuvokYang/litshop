import {mountArchivedTaskArtifacts} from '../features/archived-task-artifacts';
import {prepareNativeArchivedTaskPort} from '../features/archived-task-artifacts/native-archived-task-port';
import type {OwnedAngularMount} from '../shared/owner-mount/mount-owned-component';
import type {ArchivedTaskArtifacts} from '../features/archived-task-artifacts';
const root=document.getElementById('workspace');
if(root){
 let disposed=false,mounted:OwnedAngularMount<ArchivedTaskArtifacts>|undefined;
 const detach=prepareNativeArchivedTaskPort(window,document,port=>{
  void mountArchivedTaskArtifacts(root,port).then(mount=>{
   if(disposed)mount?.destroy();else mounted=mount;
  }).catch(()=>port.retire());
 });
 if(detach)window.addEventListener('pagehide',()=>{disposed=true;mounted?.destroy();detach();},{once:true});
}
