import {mountOwnedComponent} from '../../shared/owner-mount/mount-owned-component';
import {NATIVE_RESEARCH_OWNER,NATIVE_RESEARCH_GLYPH,type NativeResearchOwnerPort} from './native-research-owner';
import {NativeResearchPanel} from './native-research-panel';
export interface MountedNativeResearchPanel{receiveHostMessage(message:unknown):boolean;destroy():void}
export async function mountNativeResearchPanel(element:HTMLElement,port:NativeResearchOwnerPort,glyph?:(name:string)=>string):Promise<MountedNativeResearchPanel>{
 const mount=await mountOwnedComponent(element,'lit-native-research-panel',NativeResearchPanel,[{provide:NATIVE_RESEARCH_OWNER,useValue:port},...(glyph?[{provide:NATIVE_RESEARCH_GLYPH,useValue:glyph}]:[])]);
 return {receiveHostMessage:raw=>mount.alive()&&mount.ref.instance.receiveHostMessage(raw),destroy:mount.destroy};
}
