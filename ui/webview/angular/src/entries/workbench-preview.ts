import { provideZonelessChangeDetection } from '@angular/core';
import { bootstrapApplication } from '@angular/platform-browser';
import {startPreviewReload} from '../core/preview-hot-reload';
import { BrowserWorkbench } from '../features/browser-workbench/browser-workbench';

// Explicitly owner-served separate entry; no private VS Code API or writable
// native owner is acquired. Direct ng serve / random files cannot probe RPC.
const marker=document.querySelector('meta[name="litshop-owner"]');
if(marker?.getAttribute('content')==='read-only-library-preview'){
  void bootstrapApplication(BrowserWorkbench,{providers:[provideZonelessChangeDetection()]})
    .then(app=>{const stop=startPreviewReload(window);app.onDestroy(stop);window.addEventListener('pagehide',()=>app.destroy(),{once:true});})
    .catch(error=>console.error('Litshop read-only workbench initialization failed',error));
}
