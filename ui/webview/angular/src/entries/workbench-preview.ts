import { provideZonelessChangeDetection } from '@angular/core';
import { bootstrapApplication } from '@angular/platform-browser';
import { BrowserWorkbench } from '../features/browser-workbench/browser-workbench';

// Explicitly owner-served separate entry; no private VS Code API or writable
// native owner is acquired. Direct ng serve / random files cannot probe RPC.
const marker=document.querySelector('meta[name="litshop-owner"]');
if(marker?.getAttribute('content')==='read-only-library-preview'){
  void bootstrapApplication(BrowserWorkbench,{providers:[provideZonelessChangeDetection()]})
    .catch(error=>console.error('Litshop read-only workbench initialization failed',error));
}
