// Deliberately separate test-only Angular entry; not reachable from the
// ordinary preview or either native Agent/Workbench production entry.
import {acquireIndependentFixturePort,mountIndependentFixture} from '../features/independent-fixture-owner';
const root=document.getElementById('workspace');
const port=acquireIndependentFixturePort(window); // strip token synchronously
if(root){
 let disposed=false;let destroy:(()=>void)|undefined;
 window.addEventListener('pagehide',()=>{disposed=true;port?.dispose();destroy?.();},{once:true});
 void mountIndependentFixture(root,port).then(mount=>{if(disposed)mount.destroy();else destroy=mount.destroy;}).catch(()=>{port?.dispose();});
}else port?.dispose();
