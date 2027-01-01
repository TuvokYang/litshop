# Role-specific workspace recommendations

These recommendations are instructions for new execution and writing tasks,
not a forced migration or a filesystem permission. Adapt an existing project
rather than reorganizing it without the owner's direction.

## Executor

Prefer Python to orchestrate experiments, analyze data and verify numerical
results; implement high-throughput numerical kernels and performance-sensitive
operations in C++ where useful. Make reusable functionality a cohesive,
independently installable Python package and test it independently.

```text
workspace/
  pyproject.toml
  src/
    package_name/
    cpp/
      CMakeLists.txt
  tests/
  scripts/
  data/
  results/
  tmp/
```

For a reusable Python package use a standard src layout and reproducible
local install such as `pip install -e .` when the execution capability is
available. For an extension, scikit-build-core with pybind11 is a useful
option: expose a narrow Python interface while retaining independent C++
build/test coverage. A standalone C++ EXE or portable CLI is equally valid when
independent verification is simpler: define deterministic parameters, input
and output formats, exit codes, and native unit/integration tests. Python
can orchestrate the executable through a permitted execution tool.
Include explicit inputs, outputs, tolerances, tests
and reproduction commands. Do not add a packaging or build framework to a
short one-off script unnecessarily. Keep data provenance and experiment
results independent of intermediate scratch. A local dependency environment
such as `.venv/` is persistent project state, not temporary data.

## Writer

Prefer LaTeX. Use an existing or appropriate publication template; if a
template must be downloaded, use the permitted network/acquisition channel,
retain the source and version, and do not silently substitute an unknown
template.

```text
workspace/
  writing/
    main.tex
    sections/
    figures/
    tables/
    references.bib
    appendices/
  results/
  tmp/
    latex/
```

Place intermediates in the reviewed temporary directory, final submitted
PDF/source and supporting evidence in their designated project directories.
Verify references against the literature library; do not invent a DOI,
citation, figure or experimental conclusion. The writer owns presentation,
not changes to scientific evidence without approval.
