import { TestBed } from '@angular/core/testing';
import { describe, expect, it } from 'vitest';
import { LIBRARY_OWNER, LibraryOwner, type LibraryOwnerPort } from './library-owner';
import type { LibrarySnapshot, LibraryIntent } from '../../../src/library-contracts.js';

const row = { id: '7304eb65-955b-43c8-a852-2c95ff1a654a', title: '文献', revision: '1' };
const snapshot = (revision: number): LibrarySnapshot => ({
  viewRevision: revision, locale: 'zh-CN', mode: 'list_detail',
  items: [row], canSelect: true, canSearch: false, hasMore: false, canReviewMetadata: false,
});
const incoming = (revision: number) => ({ version: 1, type: 'library.snapshot', snapshot: snapshot(revision) });

describe('LibraryOwner', () => {
  it('uses the exact owner port, rejects stale revisions and never fabricates selection', () => {
    const sent: unknown[] = [];
    let receive: ((message: unknown) => void) | undefined;
    const port: LibraryOwnerPort = {
      send: message => sent.push(message),
      subscribe: listener => { receive = listener; return () => { receive = undefined; }; },
    };
    TestBed.configureTestingModule({ providers: [LibraryOwner, { provide: LIBRARY_OWNER, useValue: port }] });
    const owner = TestBed.inject(LibraryOwner);
    expect(owner.connected()).toBe(true);
    owner.start();
    owner.start();
    expect(sent).toEqual([{ version: 1, type: 'library.ready' }]);
    receive!(incoming(2));
    expect(owner.message()).toEqual(incoming(2));
    receive!(incoming(1));
    expect(owner.message()).toEqual(incoming(2));
    const valid: LibraryIntent = { type: 'library.intent', version: 1, expectedViewRevision: 2,
      requestId: 'request-2', command: { kind: 'select_item', itemId: row.id, expectedRevision: row.revision } };
    expect(owner.dispatch({ ...valid, expectedViewRevision: 1 }, 0)).toBe(false);
    expect(owner.dispatch(valid, 0)).toBe(true);
    expect(owner.message()).toEqual(incoming(2));
    expect(sent).toHaveLength(2);
    expect(sent[1]).toMatchObject({ requestId: 'library-1' });
    const previousEpoch = owner.scopes()[0]!.epoch;
    receive!({ version: 1, type: 'library.clear' });
    expect(owner.dispatch(valid, 0)).toBe(false);
    receive!(incoming(1));
    expect(owner.scopes()[0]!.epoch).toBe(previousEpoch + 1);
    expect(owner.message()).toEqual(incoming(1));
    expect(owner.dispatch({ ...valid, expectedViewRevision: 1 }, 0)).toBe(false);
    expect(owner.dispatch({ ...valid, expectedViewRevision: 1 }, 1)).toBe(true);
    expect(sent[2]).toMatchObject({ requestId: 'library-2' });
    TestBed.resetTestingModule();
    expect(receive).toBeUndefined();
  });
  it('does not default to an external or synthetic endpoint', () => {
    TestBed.configureTestingModule({ providers: [LibraryOwner] });
    const owner = TestBed.inject(LibraryOwner);
    expect(owner.connected()).toBe(false);
    owner.start();
    expect(owner.message()).toBe(null);
  });
});
