import { DOCUMENT } from '@angular/common';
import { inject } from '@angular/core';
import { acquireVsCodeLibraryOwner, type LibraryOwnerPort } from './library-owner';

/** Separate private owner and read-only shell. The latter is an explicit
 * server-supplied marker, not a fallback from a failed VS Code owner. */
export function acquireLibraryOwner(): LibraryOwnerPort | null {
  return acquireVsCodeLibraryOwner();
}
export function isReadOnlyWorkbenchPreview(): boolean {
  return inject(DOCUMENT).querySelector('meta[name="litshop-owner"]')?.getAttribute('content') === 'read-only-library-preview';
}
