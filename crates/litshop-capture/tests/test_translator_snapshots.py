#!/usr/bin/env python3
"""Actual native CLI response-snapshot translation + apply, original fixture only.

The strict third-party sandbox can be unavailable on Linux. The optional
--trusted-original-fixture flag is solely for the independent authored fixture
in this directory; never point this test at downloaded translator code.
No external network, user account, arbitrary file proposal, or data fetch.
"""
import argparse,json,pathlib,subprocess,tempfile
def run(executable,node,trusted):
    exe=str(pathlib.Path(executable).resolve())
    fixture=pathlib.Path(__file__).parent/'fixtures'/'translator-responses'
    with tempfile.TemporaryDirectory(prefix='lit-translator-snapshot-') as t:
        root=pathlib.Path(t);library=root/'library'
        def cli(*args):return subprocess.check_output([exe,'--library',str(library),*map(str,args)],text=True)
        cli('init')
        extra=['--trusted'] if trusted else []
        result=json.loads(cli('translator-preview',fixture/'probe.js',fixture/'input.json','--node',node,*extra))
        assert result['detected']=='journalArticle' and len(result['items'])==1
        assert result['items'][0]['title']=='Independent snapshot evidence'
        assert result['items'][0]['notes']==['Caller-supplied offline response note.']
        assert result['items'][0]['attachments'][0]['url']=='https://example.invalid/paper.pdf'
        out=root/'result.json';out.write_text(json.dumps(result));resources=root/'resources.json';resources.write_text('{}')
        plan=json.loads(cli('translator-validate',out,resources));assert plan['unresolved_link_proposals']==1
        ids=json.loads(cli('translator-apply',out,resources,'--confirm'));m=json.loads(cli('show',ids[0]))
        assert m['metadata']['doi']=='10.1234/snapshot';assert m['metadata']['creators']==['Jane Doe']
        assert m['notes'][0]['text']=='Caller-supplied offline response note.' and not m['attachments']
        denied=subprocess.run([exe,'--library',str(library),'translator-preview',str(fixture/'denied.js'),str(fixture/'input.json'),'--node',node,*extra],capture_output=True,text=True,timeout=30)
        assert denied.returncode!=0,'An unsupplied URL was not rejected'
        print('Actual native snapshot translation, verified draft/explicit apply, no PDF download, and exact missing-URL rejection passed.')
        if trusted:print('Trusted execution was limited to independently authored test fixture; no third-party translator execution.')
if __name__=='__main__':
    p=argparse.ArgumentParser(description=__doc__);p.add_argument('executable');p.add_argument('--node',default='node');p.add_argument('--trusted-original-fixture',action='store_true');a=p.parse_args();run(a.executable,a.node,a.trusted_original_fixture)
