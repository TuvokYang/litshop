import {computed, Injectable, signal} from '@angular/core';
import type {NativeMenuAvailability,WorkbenchMenuAction} from '../../features/native-workbench/native-chrome-owner';
import type {Menu,MenuEntry} from '../../../../src/workbench-menu-contract.js';

export type ChromeLocale='zh-CN'|'en-US';
export type MenuAction=NonNullable<MenuEntry['action']>;
/** The owning workbench publishes a fresh projection on mode/authority change. */
export interface MenuAvailability {readonly actions:readonly MenuAction[];readonly revision:number}
interface MenuFocus{menu:number;entry?:number}
const menus:readonly Menu[]=[
 {zh:'文件',en:'File',entries:[{zh:'新建文献',en:'New literature item'},{zh:'导入文献包…',en:'Import literature package…'},{zh:'导出文献包…',en:'Export literature package…'},{zh:'从 Zotero 导入…',en:'Import from Zotero…'},{zh:'文献库配置',en:'Library configuration'}]},
 {zh:'编辑',en:'Edit',entries:[{zh:'查找',en:'Find'},{zh:'高级搜索',en:'Advanced search'},{zh:'批量编辑',en:'Batch edit'},{zh:'重复文献',en:'Find duplicate literature'},{zh:'设置',en:'Settings'}]},
 {zh:'视图',en:'View',entries:[{zh:'文献库',en:'Library',action:'library'},{zh:'显示 / 隐藏右侧栏',en:'Toggle inspector',action:'inspector'},{zh:'更多 / 默认列',en:'More / default columns'},{zh:'显示 / 隐藏阅读导航',en:'Toggle reader navigation'}]},
 {zh:'工具',en:'Tools',entries:[{zh:'同步',en:'Synchronization'},{zh:'备份与恢复',en:'Backup and recovery'},{zh:'插件',en:'Plugins'},{zh:'引用',en:'Citations'},{zh:'文献检索',en:'Literature search'},{zh:'研究工作台',en:'Research workspace',action:'research'},{zh:'打开浮动 Agent 对话',en:'Open floating Agent chat'},{zh:'Agent 配置',en:'Agent settings',action:'agent-settings'},{zh:'高级操作',en:'Advanced operations'}]},
 {zh:'帮助',en:'Help',entries:[{zh:'关于 litshop',en:'About litshop'}]},
];

@Injectable()
export class MenubarStore{
  private language=signal<ChromeLocale>('zh-CN');
  private authority=signal<MenuAvailability|undefined>(undefined);
  private nativeAuthority=signal<NativeMenuAvailability|undefined>(undefined);
  private index=signal<number|undefined>(undefined);
  private focus=signal<MenuFocus|undefined>(undefined);
  readonly open=this.index.asReadonly();
  readonly focusRequest=this.focus.asReadonly();
  readonly menus=computed(()=>{
    const en=this.language()==='en-US',authority=this.authority(),native=this.nativeAuthority();
    if(native)return native.sections.map((section,index)=>({index,title:section.label,entries:section.groups.flatMap((group,g)=>group.map((row,i)=>({label:row.label,action:undefined,nativeAction:row.action,disabled:!row.enabled,groupStart:g>0&&i===0}))).map((row,index)=>({...row,index}))}));
    return menus.map((menu,index)=>({index,title:en?menu.en:menu.zh,entries:menu.entries.map((entry,index)=>({index,label:en?entry.en:entry.zh,action:entry.action,nativeAction:undefined,groupStart:false,disabled:!entry.action||!authority?.actions.includes(entry.action)}))}));
  });
  update(locale:ChromeLocale,authority:MenuAvailability,restore:boolean,native?:NativeMenuAvailability):void{
    const oldNative=this.nativeAuthority();
    if(this.language()!==locale||!!oldNative!==!!native||!native&&this.authority()!==authority)this.close(restore);
    // Real owner capability is asynchronous: keep the open native menu when
    // only availability changes, never retain an old action grant.
    this.authority.set(authority);this.nativeAuthority.set(native);this.language.set(locale);
    const opened=this.index();if(native&&opened!==undefined&&!this.menus()[opened])this.close(restore);
  }
  activateNative(menu:number,index:number,current:NativeMenuAvailability):WorkbenchMenuAction|undefined{
    const row=this.menus()[menu]?.entries[index];
    if(this.index()!==menu||this.nativeAuthority()!==current||!row?.nativeAction||row.disabled||!current.actions.includes(row.nativeAction))return;
    this.close(true);return row.nativeAction;
  }
  toggle(menu:number):void{if(this.index()===menu)this.close(true);else this.show(menu);}
  show(menu:number,edge:'first'|'last'='first'):void{
    if(!this.menus()[menu])return;
    this.index.set(menu);
    const options=this.enabled(menu),entry=edge==='first'?options[0]:options.at(-1);
    this.focus.set({menu,entry});
  }
  close(restore=false):void{
    const menu=this.index();this.index.set(undefined);
    if(restore&&menu!==undefined)this.focus.set({menu});
  }
  triggerKey(menu:number,key:string):boolean{
    if(key==='ArrowDown'||key==='ArrowUp')this.show(menu,key==='ArrowUp'?'last':'first');
    else if(key==='ArrowRight'||key==='ArrowLeft'){
      const next=(menu+(key==='ArrowRight'?1:this.menus().length-1))%this.menus().length;
      if(this.index()!==undefined)this.show(next);else this.focus.set({menu:next});
    }else return false;
    return true;
  }
  itemKey(menu:number,entry:number,key:string):boolean{
    if(key==='ArrowLeft'||key==='ArrowRight')return this.triggerKey(menu,key);
    const options=this.enabled(menu);
    if(this.index()!==menu||!options.length||!['ArrowDown','ArrowUp','Home','End'].includes(key))return false;
    const current=options.indexOf(entry),last=options.length-1;
    const next=key==='Home'?0:key==='End'?last:current<0?key==='ArrowDown'?0:last:(current+(key==='ArrowDown'?1:last))%options.length;
    this.focus.set({menu,entry:options[next]});return true;
  }
  activate(menu:number,entryIndex:number,current:MenuAvailability):MenuAction|undefined{
    const entry=this.menus()[menu]?.entries[entryIndex];
    if(this.index()!==menu||this.authority()!==current||!entry?.action||entry.disabled||!current.actions.includes(entry.action))return;
    this.close(true);return entry.action;
  }
  private enabled(menu:number):number[]{return this.menus()[menu]?.entries.filter(entry=>!entry.disabled).map(entry=>entry.index)??[];}
}
