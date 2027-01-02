import { computed, Injectable, signal } from '@angular/core';
import { Subject } from 'rxjs';
import {
  decodeLibraryHostMessage, displayItemType, matchLibraryIntent, metadataRows, researchResultRows, writableFields,
  type LibraryCommand, type LibraryIntent, type LibraryItemDetail, type LibrarySnapshot,
} from '../../../../src/library-contracts.js';
import { verificationLabels } from '../../../../src/research-evidence-presentation.js';
import { libraryLabels, type LibraryLabels, type PresentedLibraryCommand } from './library-presentation';

const defaultIconBase = new URL('./icons/', import.meta.url).href;
const iconNames = ['search', 'research', 'lit-unit', 'add', 'compose', 'attachment', 'note', 'highlight'] as const;

type IconName = typeof iconNames[number];
type IconUrls = Readonly<Record<IconName, string>>;

export interface LibraryReferenceActivation {readonly intent:LibraryIntent;readonly event:Event}
export interface LibraryRow {
  key: string;
  id: string;
  revision: string;
  title: string;
  selected: boolean;
  select?: PresentedLibraryCommand;
}
export interface LibraryListPresentation {
  source: LibrarySnapshot;
  title: string;
  rows: LibraryRow[];
  rowIcon: string;
  search?: { label: string; committed: string; icon: string };
  empty?: string;
  more?: { label: string; intent: PresentedLibraryCommand };
}
export interface LibraryInspectorPresentation {
  source: LibrarySnapshot;
  heading: string;
  addLabel: string;
  addIcon: string;
  editIcon: string;
  addOptions: { label: string; intent: PresentedLibraryCommand }[];
  fields: { key: string; label: string; value: string; edit?: { label: string; intent: PresentedLibraryCommand } }[];
  verification?: { heading: string; original: string; receipts: string; recorded?: string };
  result?: { heading: string; facts: { label: string; value: string }[] };
  counts: { label: string; count: number; icon: string }[];
}

const presented = (from: LibrarySnapshot, command: LibraryCommand): PresentedLibraryCommand => ({ from, command });

function projectList(s: LibrarySnapshot, t: LibraryLabels, icons: IconUrls): LibraryListPresentation {
  return {
    source: s, title: t.title, rowIcon: icons[s.resultListing ? 'research' : 'lit-unit'],
    rows: s.items.map(item => ({
      ...item, key: item.id + ':' + item.revision, selected: item.id === s.selectedItemId,
      select: s.canSelect ? presented(s, {kind: 'select_item', itemId: item.id, expectedRevision: item.revision}) : undefined,
    })),
    search: s.canSearch ? {label: s.pageListing ? t.metadataSearch : t.search, committed: s.query ?? '', icon: icons.search} : undefined,
    empty: s.items.length ? undefined : s.resultListing ? (s.hasMore ? t.noResultsWithMore : t.noResults)
      : s.pageListing && s.query ? t.noMatches : undefined,
    more: s.hasMore ? {label: s.pageListing || s.resultListing ? t.next : t.more, intent: presented(s, {kind: 'load_more'})} : undefined,
  };
}

function projectInspector(s: LibrarySnapshot, d: LibraryItemDetail, t: LibraryLabels, icons: IconUrls): LibraryInspectorPresentation {
  const capabilities = writableFields(s);
  const review = (c: typeof capabilities[number]): PresentedLibraryCommand => presented(s, {
    kind: 'review_field', itemId: d.summary.id, expectedRevision: d.summary.revision,
    // writableFields returns no capability without this exact digest.
    expectedManifestSha256: d.manifestSha256!, field: c.field, action: c.action,
  });
  const v = d.verification, vl = v && verificationLabels(v, s.locale);
  return {
    source: s, heading: t.info, addLabel: t.add, addIcon: icons.add, editIcon: icons.compose,
    addOptions: capabilities.filter(c => c.action === 'add').map(c => ({label: t[c.field], intent: review(c)})),
    fields: metadataRows(d).map(({field, value}) => {
      const c = capabilities.find(candidate => candidate.field === field && candidate.action === 'edit');
      return {key: field, label: t[field], value: Array.isArray(value) ? value.join('\n')
        : field === 'itemType' ? displayItemType(value, s.locale) : value,
        edit: c ? {label: t.edit + ' ' + t[field], intent: review(c)} : undefined};
    }),
    verification: v && vl ? {heading: vl.bibliography, original: vl.original,
      receipts: t.official + ' ' + v.officialReceipts + ' / ' + t.originals + ' ' + v.htmlOriginals,
      recorded: v.updatedMs === undefined ? undefined : t.recorded + ' ' + new Date(v.updatedMs).toLocaleString(s.locale),
    } : undefined,
    result: d.researchResult ? {heading: t.sealed, facts: researchResultRows(d.researchResult, s.locale)} : undefined,
    counts: ([
      ['attachments', 'attachment'], ['notes', 'note'], ['annotations', 'highlight'],
    ] as const).filter(([field]) => d[field] > 0).map(([field, icon]) => ({
      label: t[field] + ' ' + d[field], icon: icons[icon], count: d[field],
    })),
  };
}

/** One store per mounted library. No global state, optimistic selection, file access or writer. */
@Injectable()
export class LibraryStore {
  private readonly state = signal<LibrarySnapshot | null>(null);
  private readonly scopeEpoch = signal(0);
  private readonly iconBase = signal(defaultIconBase);
  private readonly sent = new Subject<LibraryIntent>();
  private readonly referenceSent = new Subject<LibraryReferenceActivation>();
  private readonly nativeReferenceMode = signal(false);
  readonly references = this.referenceSent.asObservable();
  setNativeReferenceMode(value:boolean):void{this.nativeReferenceMode.set(value);}
  private readonly menu = signal(false);
  private readonly busyState = signal(false);
  private readonly previousRevision = signal<number|null>(null);
  private readonly backSent = new Subject<number>();
  readonly busy = this.busyState.asReadonly();
  readonly backRequests = this.backSent.asObservable();
  readonly backAvailable = computed(() => this.state()?.viewRevision !== undefined && this.previousRevision() === this.state()?.viewRevision);
  readonly backLabel = computed(() => this.state()?.locale==='en-US'?'Previous page':'上一页');
  setBusy(value:boolean):void { this.busyState.set(value); if(value)this.menu.set(false); }
  setPreviousRevision(value:number|null):void { this.previousRevision.set(value); }
  previous(from:LibrarySnapshot):void{
    if(!this.busy()&&this.state()===from&&this.previousRevision()===from.viewRevision) this.backSent.next(from.viewRevision);
  }
  private nextRequest = 0;

  readonly intents = this.sent.asObservable();
  readonly menuOpen = this.menu.asReadonly();
  readonly queryDraft = signal(''); // Local form model, never a committed host query.
  private readonly icons = computed(() => Object.fromEntries(
    iconNames.map(name => [name, new URL(name + '.svg', this.iconBase()).href]),
  ) as IconUrls);
  readonly scopes = computed(() => {
    const s = this.state();
    if (!s) return [];
    const t = libraryLabels[s.locale], icons = this.icons();
    return [{epoch: this.scopeEpoch(), locale: s.locale,
      modeClass: s.mode === 'detail' ? 'detail-only' : 'list-detail',
      list: s.mode === 'list_detail' ? projectList(s, t, icons) : undefined,
      inspector: s.detail ? projectInspector(s, s.detail, t, icons) : undefined}];
  });

  setIconBase(base: string): void {
    // Called by the trusted mounting host only, not DTOs or rendered metadata.
    const url = new URL(base, defaultIconBase);
    this.iconBase.set(url.href.endsWith('/') ? url.href : url.href + '/');
  }

  accept(raw: unknown): boolean {
    const message = decodeLibraryHostMessage(raw);
    if (!message) return false;
    if (message.type === 'library.clear') {
      this.scopeEpoch.update(epoch => epoch + 1);
      this.state.set(null);
      this.menu.set(false);
      this.queryDraft.set('');
      return true;
    }
    const next = message.snapshot, prev = this.state();
    if (prev && next.viewRevision <= prev.viewRevision) return false;
    if (!prev || !prev.canSearch || !next.canSearch || prev.query !== next.query ||
        prev.mode !== next.mode || prev.pageListing !== next.pageListing) {
      this.queryDraft.set(next.canSearch ? next.query ?? '' : '');
    }
    this.menu.set(false);
    this.state.set(next);
    return true;
  }

  search(from: LibrarySnapshot): void {
    this.dispatch(presented(from, {kind: 'search', query: this.queryDraft()}));
  }

  toggleMenu(from: LibrarySnapshot): void {
    if (!this.busy() && this.state() === from && writableFields(from).some(c => c.action === 'add')) this.menu.update(v => !v);
  }

  closeMenu(): void { this.menu.set(false); }

  dispatch(action: PresentedLibraryCommand,event?:Event): void {
    // Reject even an old detached control with a reused revision after library.clear.
    if (this.busy() || this.state() !== action.from) return;
    const intent: LibraryIntent = {
      version: 1, type: 'library.intent', expectedViewRevision: action.from.viewRevision,
      requestId: 'library-' + (++this.nextRequest), command: action.command,
    };
    if (!matchLibraryIntent(action.from, intent)) return;
    this.closeMenu();
    // A native reference activation is local, not a serialized LibraryIntent
    // extension. Ordinary hosts and synthetic/programmatic selection keep
    // the existing metadata-only intent. Do not emit both paths.
    if(intent.command.kind==='select_item'&&this.nativeReferenceMode()&&event?.isTrusted===true)
      this.referenceSent.next({intent,event});
    else this.sent.next(intent);
  }
}
