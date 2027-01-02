import {TestBed} from '@angular/core/testing';
import {afterEach,describe,expect,it} from 'vitest';
import {DeclarativeArtifactView} from './declarative-html-artifact-view.js';
import {projectDeclarativeDisclosureSource} from './declarative-html-artifact.js';

describe('artifact disclosure owner view',()=>{
 afterEach(()=>TestBed.resetTestingModule());
 it('mounts a genuine native details element; click toggles and same projection keeps local state',async()=>{
  TestBed.configureTestingModule({imports:[DeclarativeArtifactView]});
  const fixture=TestBed.createComponent(DeclarativeArtifactView);
  const projection=projectDeclarativeDisclosureSource('<details><summary>Read evidence</summary><p>Verified body</p></details>')!;
  fixture.componentRef.setInput('projection',projection);await fixture.whenStable();
  const root:HTMLElement=fixture.nativeElement;
  const d=root.querySelector('details')!;
  const summary=d.querySelector('summary')!;
  expect(d.open).toBe(false);summary.click();expect(d.open).toBe(true);
  fixture.componentRef.setInput('projection',projection);await fixture.whenStable();
  expect(root.querySelector('details')).toBe(d);expect(d.open).toBe(true);
  summary.click();expect(d.open).toBe(false);
  expect(root.textContent).toContain('未执行 JS/CSS');
  expect(root.querySelector('script,a,input,iframe,form')).toBeNull();
  // A structurally-correct-looking projection is not an issued tree owner.
  fixture.componentRef.setInput('projection',{...projection});await fixture.whenStable();
  expect(root.querySelector('details')).toBeNull();
 });
});
