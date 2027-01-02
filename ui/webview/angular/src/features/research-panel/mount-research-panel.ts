import { mountOwnedComponent } from '../../shared/owner-mount/mount-owned-component';
import {ResearchPanel} from './research-panel';
import {RESEARCH_OWNER_PORT,type ResearchOwnerPort} from './research-owner';

export interface MountedResearchPanel{
 receiveHostMessage(message:unknown):boolean;
 applyArtifactDocument(raw:unknown):Promise<boolean>;
 destroy():void;
}
/** Explicit embedding seam only. Does not acquire a VS Code API, discover
 * an endpoint, create a synthetic host, or replace the production entry. */
export async function mountResearchPanel(element:HTMLElement,port:ResearchOwnerPort):Promise<MountedResearchPanel>{
 const mount=await mountOwnedComponent(element,'lit-research-panel',ResearchPanel,[{provide:RESEARCH_OWNER_PORT,useValue:port}]);
 return {receiveHostMessage:message=>mount.alive()&&mount.ref.instance.receiveHostMessage(message),applyArtifactDocument:raw=>mount.alive()?mount.ref.instance.applyArtifactDocument(raw):Promise.resolve(false),destroy:mount.destroy};
}
