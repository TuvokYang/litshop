import {mountNativeReaderOwner} from '../features/native-reader-owner';
// This entrypoint is private to the actual existing native owner. It never
// starts a public HTTP preview nor acquires any VS Code/agent API.
const root=document.getElementById('workspace');
if(root&&document.URL==='https://litshop.localhost/browser.html'){
 void mountNativeReaderOwner(root).then(mounted=>window.addEventListener('pagehide',()=>mounted.destroy(),{once:true}))
  .catch(error=>console.error('Litshop native reader owner could not initialize',error));
}
