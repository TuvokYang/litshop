# litshop release policy

The product uses semantic versioning (SemVer 2.0.0), with tags prefixed by
`v`. The development checkpoint numbers used before GitHub (such as V106)
are historical identifiers, not delivery tags.

| Branch | Tag example | Meaning |
| --- | --- | --- |
| dev | v0.1.0-alpha.1 | Tested development milestone |
| dev | v0.1.0-beta.1 | Feature-complete integration test candidate |
| dev | v0.1.0-rc.1 | Official-release candidate |
| main | v0.1.0 | Formal release |

MAJOR identifies incompatible changes, MINOR backward-compatible additions,
PATCH fixes. Before 1.0.0, communicate API maturity explicitly. Increase the
prerelease counter for every distinct validated milestone in the same phase.
Never overwrite or reuse a published tag. V1.0.0 requires all agreed acceptance
gates, including the real target platform and performance measurements, to pass.

Feature branches are developed and merged locally. All development builds,
integration tests, UI validation and performance work run locally. Save each
completed locally verified feature (or coherent validated component) to its
remote feature branch, without transient work-in-progress or test pushes.
Consolidate meaningful validated milestones on dev. Remote CI jobs are
restricted to main, which is reserved for formal releases. Keep performance harnesses and generated validation output separate
from the source repository. Do not commit credentials or unreviewed binaries.
