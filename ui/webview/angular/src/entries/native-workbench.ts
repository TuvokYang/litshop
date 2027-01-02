import {DestroyRef,inject,provideZonelessChangeDetection} from '@angular/core';
import {bootstrapApplication} from '@angular/platform-browser';
import {BrowserWorkbench} from '../features/browser-workbench/browser-workbench';
import {NativeReaderStore,NATIVE_READER_OWNER_PORT} from '../features/native-reader';
import {NativeReadHost,connectPrivateNativeWorkbench} from '../features/native-workbench/native-read-host';
import {NATIVE_TASK_OWNER,preparePrivateNativeTaskOwner} from '../features/native-workbench/native-task-owner';
import {NATIVE_CHROME_OWNER,preparePrivateNativeChromeOwner} from '../features/native-workbench/native-chrome-owner';
import {NATIVE_ARTIFACT_OWNER,preparePrivateNativeArtifacts} from '../features/native-workbench/native-artifact-owner';
import {NativeTaskRefreshBus} from '../features/native-workbench/native-task-refresh';
import {BROWSER_READ_HOST} from '../core/read-only-library-port';
import {BROWSER_SELECTION_STORAGE} from '../features/browser-workbench/browser-workbench-store';
// Bind actual private owner before asynchronous Angular bootstrap; only the
// canonical top-level custom-protocol page may use this native read bridge.
const owner=connectPrivateNativeWorkbench(window,document);
if(owner){
 const preparedTask=preparePrivateNativeTaskOwner(window,document);
 const chrome=preparePrivateNativeChromeOwner(window,document);
 const preparedArtifact=preparePrivateNativeArtifacts(window,document);
 void bootstrapApplication(BrowserWorkbench,{providers:[provideZonelessChangeDetection(),NativeReaderStore,
  {provide:NATIVE_READER_OWNER_PORT,useValue:owner.reader},
  {provide:BROWSER_READ_HOST,useFactory:()=>owner.createReadHost(inject(NativeReaderStore))},
  NativeTaskRefreshBus,{provide:NATIVE_CHROME_OWNER,useValue:chrome??null},
  {provide:NATIVE_TASK_OWNER,useFactory:()=>{
    const host=inject(BROWSER_READ_HOST),bus=inject(NativeTaskRefreshBus),destroy=inject(DestroyRef);
    const task=host instanceof NativeReadHost?preparedTask?.attach(host,reason=>bus.notify(reason)):undefined;
    if(task)destroy.onDestroy(()=>task.dispose());
    return task??null;
  }},
  {provide:NATIVE_ARTIFACT_OWNER,useFactory:()=>{const task=inject(NATIVE_TASK_OWNER,{optional:true});return task?preparedArtifact?.attach(task)??null:null;}},
  {provide:BROWSER_SELECTION_STORAGE,useValue:null},
 ]}).then(app=>window.addEventListener('pagehide',()=>{try{app.destroy();}finally{preparedArtifact?.dispose();preparedTask?.dispose();chrome?.dispose();owner.dispose();}},{once:true}))
  .catch(error=>{preparedArtifact?.dispose();preparedTask?.dispose();chrome?.dispose();owner.dispose();console.error('Litshop private workbench initialization failed',error);});
}
