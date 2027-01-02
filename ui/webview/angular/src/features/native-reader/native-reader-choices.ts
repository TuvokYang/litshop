import {ChangeDetectionStrategy,Component,computed,effect,inject,input,Injectable,signal,untracked} from '@angular/core';
import {NativeReaderStore} from './native-reader-store';
import {ReadOnlyLibraryPort} from '../../core/read-only-library-port';
import {Icon} from '../../shared/icon/icon';
const icon={pdf:'icons/pdf.svg',publication:'icons/document.svg',epub:'icons/lit-unit.svg',rich_note:'icons/note.svg'} as const;
@Injectable()
export class NativeReaderChoicesStore{
 private readonly reader=inject(NativeReaderStore,{optional:true});
 private readonly library=inject(ReadOnlyLibraryPort);
 private handledReady=0;
 private readonly language=signal<'zh-CN'|'en-US'>('zh-CN');
 setLocale(locale:'zh-CN'|'en-US'){this.language.set(locale);}
 readonly busy=computed(()=>this.library.status()==='loading');
 readonly choices=computed(()=>{const view=this.reader?.view(),en=this.language()==='en-US';return view?{...view,label:en?'Attachments and notes':'附件与笔记',more:en?'Showing partial attachment and note choices':'仅显示部分附件与笔记',choices:view.choices.map(row=>{
  const suffix=row.kind==='publication'?/\.(html?|md|markdown)$/i.exec(row.title)?.[1]?.toLowerCase():undefined;
  const typeLabel=row.kind==='pdf'?'PDF':row.kind==='epub'?'EPUB':row.kind==='rich_note'?(en?'Note':'笔记'):suffix?.startsWith('htm')?'HTML':suffix?'MD':en?'Document':'文档';
  return {...row,icon:icon[row.kind],label:(row.kind==='rich_note'?(en?'Open note: ':'打开笔记：'):(en?'Open attachment: ':'打开附件：'))+row.title,typeLabel};
 })}:null;});
 constructor(){
  effect(()=>{const epoch=this.reader?.readinessEpoch()??0,ready=this.reader?.connected()??false,status=this.library.status();untracked(()=>{
   if(!ready||epoch<=this.handledReady||status!=='ready')return;
   this.handledReady=epoch;
   if(!this.reader?.view()&&this.library.selection().itemId)void this.library.reselectCurrent();
  });});
 }
 open(serial:number,handle:string,event:Event){if(!this.busy())return this.reader?.openDocument(serial,handle,event)??false;return false;}
}
@Component({selector:'lit-native-reader-choices',standalone:true,imports:[Icon],providers:[NativeReaderChoicesStore],changeDetection:ChangeDetectionStrategy.OnPush,
 template:`@if(store.choices();as view){<div class="library-reader-documents" role="group" [attr.aria-label]="view.label">
 @for(choice of view.choices;track choice.handle){<button type="button" class="ghost library-reader-document" [attr.aria-label]="choice.label" [title]="choice.title" [disabled]="store.busy()" (click)="store.open(view.serial,choice.handle,$event)"><img litIcon class="library-glyph" [src]="choice.icon"><span class="library-value">{{choice.title}}</span><small class="muted">{{choice.typeLabel}}</small></button>}
 @if(view.truncated){<span class="muted">{{view.more}}</span>}
 </div>}`,
 styles:'.library-reader-documents{display:flex;flex-direction:column;gap:3px;min-width:0}.library-reader-document{width:100%;display:flex;align-items:center;gap:6px;text-align:left;min-width:0;padding:3px 4px;line-height:1.4}.library-reader-document .library-value{flex:1;min-width:0;overflow-wrap:anywhere}.library-reader-document small{white-space:nowrap;flex:none;font-size:11px}',
})export class NativeReaderChoices{
 readonly locale=input<'zh-CN'|'en-US'>('zh-CN');
 protected readonly store=inject(NativeReaderChoicesStore);
 constructor(){effect(()=>{const locale=this.locale();untracked(()=>this.store.setLocale(locale));});}
}
