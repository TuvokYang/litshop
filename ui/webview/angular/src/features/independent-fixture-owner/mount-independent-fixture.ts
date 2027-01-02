import {mountOwnedComponent} from '../../shared/owner-mount/mount-owned-component';
import {IndependentFixture} from './independent-fixture';
import {INDEPENDENT_FIXTURE_PORT,type IndependentFixturePort} from './independent-fixture-port';
export async function mountIndependentFixture(element:HTMLElement,port:IndependentFixturePort|undefined){
 const mount=await mountOwnedComponent(element,'lit-independent-fixture',IndependentFixture,port?[{provide:INDEPENDENT_FIXTURE_PORT,useValue:port}]:[]);
 return {destroy:mount.destroy};
}
