#!/usr/bin/env python3
"""Actual pre-PDF native capture resumed by the PDF-capable native CLI.
Only a self-authored local fixture, no browser/account or network.
"""
import argparse,hashlib,json,pathlib,subprocess,tempfile
p=argparse.ArgumentParser(description=__doc__);p.add_argument('old_cli');p.add_argument('new_cli');a=p.parse_args()
old=pathlib.Path(a.old_cli).resolve(strict=True);new=pathlib.Path(a.new_cli).resolve(strict=True)
sha=lambda path:hashlib.sha256(path.read_bytes()).hexdigest()
with tempfile.TemporaryDirectory(prefix='lit-pre-pdf-replay-') as d:
    root=pathlib.Path(d);lib=root/'library';request=root/'capture.json';uid='c04ad34e-b662-4b7c-8f5a-12532bd7f40a'
    request.write_text(json.dumps({'api_version':1,'operation_id':uid,'title':'Pre-PDF exact replay fixture','html':'<p>Independent old snapshot</p>','selection':'Old selected evidence','metadata':{'DOI':'10.1234/old'}}))
    def cli(exe,*args):return subprocess.check_output([str(exe),'--library',str(lib),*map(str,args)],text=True,timeout=60)
    cli(old,'init');assert uid in cli(old,'capture-json',request);before=json.loads(cli(old,'show',uid));assert len(before['attachments'])==1
    assert uid in cli(new,'capture-json',request);after=json.loads(cli(new,'show',uid));assert before==after and len(cli(new,'list').strip().splitlines())==1;cli(new,'verify',uid)
    print(json.dumps({'old_sha256':sha(old),'new_sha256':sha(new),'actual_pre_pdf_operation_replay':True,'native_manifest_exact_unchanged':True,'one_unit_only':True}))
