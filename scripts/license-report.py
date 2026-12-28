#!/usr/bin/env python3
"""Generate a locked Cargo dependency inventory for manual distribution review.

Package license metadata is not a legal compliance verdict. Runtime DLLs, Node,
PDFium, libmpv, Tesseract, CSL styles, and any separately installed plugins are
not fully represented in Cargo metadata and need their own review.
"""
import argparse,json,subprocess
from pathlib import Path

def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument('--output', required=True, type=Path)
    p.add_argument('--offline', action='store_true')
    a=p.parse_args()
    root=Path(__file__).resolve().parent.parent
    command=['cargo','metadata','--locked','--format-version','1']
    if a.offline:command.append('--offline')
    meta=json.loads(subprocess.check_output(command,cwd=root))
    packages=[]
    workspace=set(meta['workspace_members'])
    for package in sorted(meta['packages'],key=lambda x:(x['name'],x['version'],str(x['source']))):
        packages.append(dict(name=package['name'],version=package['version'],source=package['source'] or ('workspace' if package['id'] in workspace else 'vendored/local'),license_expression=package.get('license'),license_file_declared=bool(package.get('license_file')),repository=package.get('repository')))
    report=dict(format='lit-cargo-license-inventory-v1',package_count=len(packages),packages=packages,
        further_review=['Native PDFium runtime (pinned Chromium branch 8179 assets)','Native libmpv LGPL distribution and dependent DLLs','Tesseract binary and language data','Node runtime and user-installed plugin/XPI packages','CSL style data/locale licensing and attributions','GPU platform SDK/runtime and bundled fonts/icons'],
        boundary='Metadata inventory only. Missing or combined license expressions require human review. No runtime distribution/license compliance claim.')
    with a.output.open('x',encoding='utf-8') as f: json.dump(report,f,indent=2,ensure_ascii=False)
    print(f"{len(packages)} Cargo packages; {sum(not x['license_expression'] and not x['license_file_declared'] for x in packages)} without license metadata (includes local workspace). Review separate runtimes.")

if __name__=='__main__':main()
