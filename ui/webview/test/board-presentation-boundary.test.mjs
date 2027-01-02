import test from 'node:test';
import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import * as cards from '../dist/board-card-presentation.js';
import * as projection from '../dist/board-projection.js';
import * as journal from '../dist/board-event-journal.js';
import * as legacyCards from '../dist/research-board-graph.js';
import * as legacyProjection from '../dist/research-board-shell.js';
import * as legacyJournal from '../dist/research-board-events.js';

test('legacy renderer exports use exactly the same owner projection, receipt decoder and card presentation functions',()=>{
 assert.equal(cards.boardCardPresentation,legacyCards.boardCardPresentation);
 assert.equal(cards.boardCoordinatorPresentation,legacyCards.boardCoordinatorPresentation);
 assert.equal(projection.projectBoardProjection,legacyProjection.projectBoardProjection);
 assert.equal(journal.boardSequence,legacyJournal.boardSequence);
 assert.equal(journal.decodeBoardEventBatch,legacyJournal.decodeBoardEventBatch);
 assert.equal(journal.projectBoardEvents,legacyJournal.projectBoardEvents);
});

test('pure modules and browser RPC owner decoder no longer import the imperative board renderers',async()=>{
 for(const name of ['board-card-presentation','board-projection','board-event-journal','browser-host']){
  const source=await readFile(new URL('../dist/'+name+'.js',import.meta.url),'utf8');
  assert.doesNotMatch(source,/from ['"]\.\/(?:research-board-(?:graph|shell|events)|projected-conveyor|task-card-hover)\.js['"]/);
  if(name!=='browser-host')assert.doesNotMatch(source,/\b(?:document\.createElement|appendChild|replaceChildren)\(/);
 }
});
