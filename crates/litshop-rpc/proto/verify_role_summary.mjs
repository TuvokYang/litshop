// Wire-only regression for optional role and summary fields. Real scheduler
// validity is tested separately by research_role_summary_actual.rs.
import assert from "node:assert/strict";
import { create, fromBinary, toBinary } from "@bufbuild/protobuf";
import { ResearchRole, ResearchTaskProjectionSchema } from "./generated/ts/litshop/application/v1/application_pb.ts";

const projectId = "0d285f55-4806-4a2e-9d6e-2f9eb106a911";
const taskId = "1d285f55-4806-4a2e-9d6e-2f9eb106a911";
const attemptId = "2d285f55-4806-4a2e-9d6e-2f9eb106a911";
const bindingId = "3d285f55-4806-4a2e-9d6e-2f9eb106a911";
const generation = 9007199254740993n;
const revision = 9007199254740994n;
const sourceRevision = 9007199254740995n;
const at = 9007199254740996n;
const roundtrip = value => fromBinary(
  ResearchTaskProjectionSchema, toBinary(ResearchTaskProjectionSchema, create(ResearchTaskProjectionSchema, value))
);
const absent = roundtrip({ id: taskId, revision, title: "Authored title" });
assert.equal(absent.assignedRole, undefined);
assert.equal(absent.committedSummary, undefined);
assert.equal(absent.actualAttemptAgent, undefined);
for (const role of [ResearchRole.COORDINATOR, ResearchRole.EXECUTOR, ResearchRole.REVIEWER, ResearchRole.VERIFIER, ResearchRole.WRITER]) {
  const assignment = {
    projectId, projectGeneration: generation, bindingId, bindingRevision: revision,
    profileId: "fixture-profile", profileRevision: 7n, role, name: "Fixture role"
  };
  const value = roundtrip({
    id: taskId, revision, title: "Authored title",
    assignedRole: assignment,
    committedSummary: {
      source: { projectId, projectGeneration: generation, taskId, taskRevision: revision, sourceRevision, attemptId },
      profile: { profileId: "independent-summary-profile", profileRevision: 9n },
      title: "Summary title", overview: "Fixture summary text", committedAtMs: at
    }
  });
  assert.equal(value.assignedRole.role, role);
  assert.equal(value.assignedRole.projectGeneration, generation);
  assert.equal(value.assignedRole.bindingRevision, revision);
  assert.equal(value.committedSummary.source.sourceRevision, sourceRevision);
  assert.equal(value.committedSummary.source.attemptId, attemptId);
  assert.equal(value.committedSummary.committedAtMs, at);
  assert.equal(value.title, "Authored title");
  assert.equal(value.committedSummary.profile.profileId, "independent-summary-profile");
  assert.equal(value.actualAttemptAgent, undefined);
}
console.log("PASS role/summary optional protobuf fields, all five role values, exact uint64, independent summary profile");
