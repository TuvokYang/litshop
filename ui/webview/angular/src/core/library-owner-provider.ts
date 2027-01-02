import { DOCUMENT } from '@angular/common';
import { inject } from '@angular/core';
import { acquireVsCodeLibraryOwner, type LibraryOwnerPort } from './library-owner';
import { ReadOnlyLibraryPort } from './read-only-library-port';

/** Preview is an explicit server-owned HTML marker, never a query-string
 * or a fallback from a failed private VS Code owner. */
export function acquireLibraryOwner(): LibraryOwnerPort | null {
  const embedded = acquireVsCodeLibraryOwner();
  if (embedded) return embedded;
  const doc = inject(DOCUMENT);
  const owner = doc.querySelector('meta[name="litshop-owner"]');
  return owner?.getAttribute('content') === 'read-only-library-preview' ? inject(ReadOnlyLibraryPort) : null;
}
