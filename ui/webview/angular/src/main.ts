import { bootstrapApplication } from '@angular/platform-browser';
import { App } from './app/app';
import { provideZonelessChangeDetection } from '@angular/core';
import { LIBRARY_OWNER } from './core/library-owner';
import { acquireLibraryOwner } from './core/library-owner-provider';

// Angular 21 is zoneless by default. Explicit provider documents the required
// host boundary and ensures signal changes wake each OnPush component.
bootstrapApplication(App, {
  providers: [
    provideZonelessChangeDetection(),
    { provide: LIBRARY_OWNER, useFactory: acquireLibraryOwner },
  ],
}).catch(error => console.error('Litshop WebView failed to initialize', error));
