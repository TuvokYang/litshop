#!/usr/bin/env python3
"""Build deterministic installable source ZIPs, Chrome/Edge and Firefox."""
from pathlib import Path
import argparse,json,zipfile
parser=argparse.ArgumentParser();parser.add_argument('output_dir',nargs='?',default='dist');args=parser.parse_args();root=Path(__file__).resolve().parent;out=Path(args.output_dir);out.mkdir(parents=True,exist_ok=True)
files=['popup.html','popup.js',*sorted(str(p.relative_to(root)).replace('\\','/') for p in (root/'_locales').rglob('messages.json')),*sorted(str(p.relative_to(root)).replace('\\','/') for p in (root/'icons').glob('*.png')),'icons/lit-unit.svg']
for browser,manifest in [('chromium','manifest.json'),('firefox','manifest-firefox.json')]:
    target=out/f'lit-connector-{browser}.zip';m=json.loads((root/manifest).read_text());assert m['default_locale']=='en' and all(v in files for v in m['icons'].values()) and '_locales/zh_CN/messages.json' in files and '_locales/en/messages.json' in files
    with zipfile.ZipFile(target,'w',compression=zipfile.ZIP_DEFLATED,compresslevel=9) as z:
        for name,source in [('manifest.json',manifest),*((n,n) for n in files)]:
            info=zipfile.ZipInfo(name,(2020,1,1,0,0,0));info.compress_type=zipfile.ZIP_DEFLATED;info.external_attr=0o644<<16;z.writestr(info,(root/source).read_bytes())
    print(target)
