/** Optional owner-only mount seam. This module is never loaded by the default
 * HTTP preview. A future native SDK loads the same assets in a marked root
 * (data-litshop-native-host) and injects its already-reviewed physical port.
 * No automatic bridge discovery and no feature activation here. */
import {mountBrowserWorkbench} from './browser.js';
import {BrowserReadHost} from './browser-host.js';
import {createNativeWorkbenchReadTransport,type NativeWorkbenchReadPort} from './native-workbench-read-transport.js';
export function mountNativeReadWorkbench(root:HTMLElement,port:NativeWorkbenchReadPort,scope:string){
 if(!root.hasAttribute('data-litshop-native-host'))throw Error('Explicit native read root required');
 const transport=createNativeWorkbenchReadTransport(port,scope);
 try{
  const mounted=mountBrowserWorkbench(root,new BrowserReadHost(transport.fetch),'native-read');
  return {...mounted,dispose:()=>{mounted.workbench.dispose();transport.dispose();}};
 }catch(error){transport.dispose();throw error;}
}
