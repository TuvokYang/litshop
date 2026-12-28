#!/usr/bin/env python3
"""Actual native metadata-edit/date export/reimport and real document render.

Only independent synthetic records, local trusted Pandoc/LibreOffice, no user
profile or external service. Explicit reviewed native metadata update path;
source CSL JSON and unit revision checks retained.
"""
import argparse
import hashlib
import json
import pathlib
import subprocess
import tempfile
from test_headless_libreoffice import docx,odt
from apply_citations import apply

FORMATS=[('csl-json','json'),('ris','ris'),('bibtex','bib'),('endnote','enw')]

def sha(path):return hashlib.sha256(pathlib.Path(path).read_bytes()).hexdigest()
def run(exe,pandoc,soffice):
    exe=pathlib.Path(exe).resolve(strict=True);pandoc=pathlib.Path(pandoc).resolve(strict=True);binary_sha=sha(exe)
    with tempfile.TemporaryDirectory(prefix='lit-manual-date-') as d:
        root=pathlib.Path(d);lib=root/'library';restored=root/'restored';roundtrips=0;source=root/'source.json'
        source.write_text(json.dumps([{'title':'Independent calendar evidence','type':'article-journal','author':[{'family':'Doe','given':'Jane'}],'container-title':'Fixture Journal','issued':{'date-parts':[[2024,2,29]],'circa':True}}]),encoding='utf-8');source_sha=sha(source)
        def cli(library,*args,fail=False):
            p=subprocess.run([str(exe),'--library',str(library),*map(str,args)],text=True,capture_output=True,timeout=80)
            if fail:
                assert p.returncode!=0 and 'panicked' not in p.stderr,p.stderr
                return p.stderr
            assert p.returncode==0,p.stderr
            return p.stdout
        id=json.loads(cli(lib,'import-bibliography',source))[0];initial=json.loads(cli(lib,'show',id));assert initial['metadata']['date']=='2024-02-29~';original=initial['metadata']['extra']['csl_json'];assert initial['metadata']['extra']['lit_source_date_display_v1']=='2024-02-29~'
        def edit(date):
            before=json.loads(cli(lib,'show',id));patch=root/'patch.json';preview=root/'preview.json';patch.write_text(json.dumps({'date':date}),encoding='utf-8')
            pending=json.loads(cli(lib,'metadata-preview',patch,id));assert len(pending)==1 and pending[0]['before']['date']==before['metadata']['date'] and pending[0]['after']['date']==date
            preview.write_text(json.dumps(pending),encoding='utf-8');assert json.loads(cli(lib,'show',id))==before
            cli(lib,'metadata-apply',preview,'--confirm');m=json.loads(cli(lib,'show',id));assert m['metadata']['date']==date and m['metadata']['extra']['csl_json']==original and m['metadata']['extra']['lit_source_date_display_v1']=='2024-02-29~';cli(lib,'verify',id);return m
        def project(library,uid):return json.loads(cli(library,'export-bibliography','--format','csl-json',uid))[0]
        def portable(case,expected,expected_native,exact_single=False):
            nonlocal roundtrips
            assert project(lib,id)['issued']==expected,(case,project(lib,id))
            for fmt,ext in FORMATS:
                output=cli(lib,'export-bibliography','--format',fmt,id);path=root/f'{roundtrips}-{case}.{ext}';path.write_text(output,encoding='utf-8')
                if fmt=='ris' and not exact_single:assert 'DA  - ' in output and 'PY  - ' not in output,output
                if fmt=='bibtex' and not exact_single:assert '  date = ' in output and '  year = ' not in output,output
                other=root/f'reimport-{roundtrips}';uid=json.loads(cli(other,'import-bibliography',path))[0];m=json.loads(cli(other,'show',uid));assert m['metadata']['date']==expected_native,(case,fmt,m['metadata']['date'])
                assert project(other,uid)['issued']==expected,(case,fmt,project(other,uid));cli(other,'verify',uid);roundtrips+=1
        def citation(revision=5):
            request=root/'request.json';request.write_text(json.dumps({'api_version':1,'document_id':'manual-date-fixture','document_revision':revision,'style':'apa','locale':'en-US','clusters':[{'id':'c1','items':[{'unit_id':id,'locator':'42','label':'page'}]}]}),encoding='utf-8');return request
        edit('2024-02-29');portable('exact',{'date-parts':[[2024,2,29]]},'2024-02-29',True)
        # User changing an imported approximation into an exact date must not
        # resurrect the source circa flag, even though raw CSL is preserved.
        assert 'circa' not in project(lib,id)['issued']
        for idx,raw in enumerate(['2024-02-31','2024-13','2024-02-29 trailing text','2022?','2022/..','2023/2022']):
            edit(raw);portable(f'literal-{idx}',{'literal':raw},raw)
            for backend in ([],['--pandoc',str(pandoc)]):
                error=cli(lib,'csl-render',citation(),*backend,fail=True);assert 'date' in error.lower(),error
        edit('2024/2/29~');portable('circa',{'date-parts':[[2024,2,29]],'circa':True},'2024-02-29~')
        edit('2022-11/2023-02-03');portable('range',{'date-parts':[[2022,11],[2023,2,3]]},'2022-11/2023-02-03')
        error=cli(lib,'csl-render',citation(),fail=True);assert 'cannot render intervals' in error,error
        output=json.loads(cli(lib,'csl-render',citation(),'--pandoc',pandoc));assert output['clusters'][0]['text']['plain']=='(Doe, 2022–2023, p. 42)';assert '<i>Fixture Journal</i>' in output['bibliography'][0]['text']['html']
        # Render actual managed documents in real Writer, verify output spans
        # contain the exact selected range, locator, and italic bibliography.
        import fitz
        profile=root/'writer-profile';pdfdir=root/'pdf';pdfdir.mkdir();office=[]
        for ext,generator in [('docx',docx),('odt',odt)]:
            original_doc=root/f'source.{ext}';generator(original_doc);h=sha(original_doc);result=root/f'range-{ext}.{ext}'
            assert apply(original_doc,result,output,'manual-date-fixture',5,True)==2;assert sha(original_doc)==h
            subprocess.run([soffice,f'-env:UserInstallation={profile.as_uri()}','--headless','--convert-to','pdf','--outdir',str(pdfdir),str(result)],check=True,capture_output=True,timeout=90)
            pdf=pdfdir/(result.stem+'.pdf');assert pdf.is_file()
            with fitz.open(pdf) as d:
                text=' '.join(' '.join(p.get_text() for p in d).split());assert '(Doe, 2022–2023, p. 42)' in text and 'Unchanged paragraph.' in text and 'Independent calendar evidence' in text
                spans=[s for p in d for b in p.get_text('dict')['blocks'] for l in b.get('lines',[]) for s in l['spans']];italic=' '.join(' '.join(s['text'] for s in spans if s['flags']&2 or any(k in s['font'].lower() for k in ('italic','oblique'))).split());assert 'Fixture Journal' in italic
            office.append({'format':ext,'actual_pdf_sha256':sha(pdf),'exact_range_locator_and_italics':True,'original_unchanged':True})
        # Corrupted structured CSL raw/calendar inputs remain source evidence,
        # never cause the upstream parser to truncate or panic.
        malformed=[{'raw':'2024-00-00'},{'raw':'2024-02-31'},{'raw':'2024-02-29garbage'},{'date-parts':[[2024,2,31]]},{'date-parts':[[2024,None,3]]},{'date-parts':[[2024]],'raw':'2023'},{'date-parts':[[2024,2,31]],'raw':'2023'}]
        for i,issued in enumerate(malformed):
            path=root/f'malformed-{i}.json';path.write_text(json.dumps([{'title':f'Malformed source fixture {i}','issued':issued}]),encoding='utf-8');uid=json.loads(cli(lib,'import-bibliography',path))[0];assert project(lib,uid)['issued']==issued
            r=root/'malformed-request.json';r.write_text(json.dumps({'api_version':1,'document_id':'malformed','style':'apa','clusters':[{'id':'c','items':[{'unit_id':uid}]}]}),encoding='utf-8')
            for backend in ([],['--pandoc',str(pandoc)]):assert 'date' in cli(lib,'csl-render',r,*backend,fail=True).lower()
            if i in (5,6):
                label='conflicting source dates:' if i==5 else 'invalid source date components:'
                ris=cli(lib,'export-bibliography','--format','ris',uid);assert 'DA  - '+label in ris and 'PY  - ' not in ris
                bib=cli(lib,'export-bibliography','--format','bibtex',uid);assert label in bib and '  year = ' not in bib
                assert '%D '+label in cli(lib,'export-bibliography','--format','endnote',uid)
            cli(lib,'verify',uid)
        # Complete independent source restore after all manual revisions.
        pack=root/'date.lit';cli(lib,'export',id,pack);cli(restored,'import',pack);cli(restored,'verify',id)
        assert json.loads(cli(restored,'show',id))['metadata']==json.loads(cli(lib,'show',id))['metadata'];assert sha(source)==source_sha and sha(exe)==binary_sha
        print(json.dumps({'cli_sha256':binary_sha,'actual_reviewed_manual_metadata_edits':9,'portable_date_roundtrips':roundtrips,'invalid_manual_both_engines_rejected':6,'malformed_structured_source_both_engines_rejected':len(malformed),'source_raw_unchanged':True,'independent_lit_restore_verified':True,'actual_local_pandoc_range_locator':output['clusters'][0]['text']['plain'],'actual_libreoffice_documents':office},indent=2))
if __name__=='__main__':
    p=argparse.ArgumentParser(description=__doc__);p.add_argument('executable');p.add_argument('--pandoc',default='/usr/bin/pandoc');p.add_argument('--soffice',default='soffice');a=p.parse_args();run(a.executable,a.pandoc,a.soffice)
