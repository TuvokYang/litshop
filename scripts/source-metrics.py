#!/usr/bin/env python3
"""Reproducible physical own-source metric (including comments/blank lines).
Exclude dependency/vendor code, build caches, documents and benchmark artifacts.
Not a feature coverage, safety or performance metric.
"""
from collections import defaultdict
from pathlib import Path
import json
ROOT=Path(__file__).resolve().parent.parent
EXCLUDED={'target','node_modules','vendor','__pycache__','.git','runtime','benchmarks','docs','.agents','.codex','.aws'}
EXTENSIONS={'.rs','.ts','.js','.cjs','.py','.sh','.ps1'}
rows=[]
for path in ROOT.rglob('*'):
    relative=path.relative_to(ROOT)
    if not path.is_file() or path.is_symlink() or any(p in EXCLUDED for p in relative.parts) or path.suffix not in EXTENSIONS:continue
    rows.append((relative,len(path.read_bytes().splitlines())))
def metric(predicate):
    matches=[(p,n) for p,n in rows if predicate(p)]
    return {'files':len(matches),'physical_lines':sum(n for _,n in matches)}
rust_per_crate=defaultdict(int)
for p,n in rows:
    if p.suffix=='.rs':rust_per_crate[p.parts[1] if p.parts[0]=='crates' else p.parts[0]]+=n
print(json.dumps({
    'total_own_selected_source':metric(lambda p:True),
    'rust_all':metric(lambda p:p.suffix=='.rs'),
    'rust_src_directories_including_inline_tests':metric(lambda p:p.suffix=='.rs' and (p.parts[0]=='src' or p.parts[0]=='crates' and len(p.parts)>2 and p.parts[2]=='src')),
    'rust_separate_test_and_bench_files':metric(lambda p:p.suffix=='.rs' and (p.parts[0]=='tests' or 'tests' in p.parts or 'benches' in p.parts)),
    'typescript_javascript':metric(lambda p:p.suffix in {'.ts','.js','.cjs'}),
    'python_shell':metric(lambda p:p.suffix in {'.py','.sh','.ps1'}),
    'rust_physical_lines_per_crate':dict(sorted(rust_per_crate.items(),key=lambda item:-item[1])),
    'method':'physical splitlines, comments/blank lines included; excludes third-party vendor code, build caches, docs, benchmark directory; not a completeness metric',
},indent=2))
