#!/usr/bin/env python3
"""Actual native CLI smoke using the independently authored rich fixture.
Generate with make_zotero11_rich_fixture.py and supply trusted PDFium. No network
or live user library. Disposable native library; source hashes checked.
"""
import argparse, hashlib, json, os, pathlib, shutil, subprocess, tempfile, time
p=argparse.ArgumentParser()
p.add_argument('cli',type=pathlib.Path)
p.add_argument('fixture',type=pathlib.Path)
p.add_argument('pdfium',type=pathlib.Path)
a=p.parse_args()
def digest(p):
    with p.open('rb') as f:return hashlib.file_digest(f,'sha256').hexdigest()
cli_sha=digest(a.cli);print('CLI SHA256:',cli_sha,flush=True)
a.pdfium=a.pdfium.resolve()
expected=json.loads((a.fixture/'expected.json').read_text())
src=a.fixture/'source'
assert 'SQL-authored' in expected['origin']
def verify_source():
    assert all(digest(src/n)==h for n,h in expected['source_hashes'].items())
verify_source()
env=os.environ.copy();env.pop('LIT_PDFIUM_PATH',None)
def run(lib,*args):
    return subprocess.check_output([str(cli),'--library',str(lib),*map(str,args)],env=env,text=True)
def listing(lib):
    return [line.split('\t',1) for line in run(lib,'list').splitlines()]
with tempfile.TemporaryDirectory(prefix='lit-rich-cli-') as td:
    root=pathlib.Path(td);cli=root/('litshop.exe' if os.name=='nt' else 'litshop');shutil.copy2(a.cli,cli);assert digest(cli)==cli_sha
    lib=root/'library';run(lib,'init')
    run(lib,'collection-create','0','Research')
    now=time.monotonic()
    report=json.loads(run(lib,'import-zotero',src,'--pdfium',a.pdfium))
    elapsed=time.monotonic()-now
    print('report:',json.dumps(report,ensure_ascii=False),flush=True)
    assert report['imported_units']==4 and report['imported_collections']==3
    assert report['attachments']==3 and report['notes']==2 and report['annotations']==2
    linked_images=expected.get('linked_images',False)
    assert report['unresolved_annotation_geometry']==1 and report['resolved_relations']==(8 if linked_images else 7) and report['unresolved_relations']==(6 if linked_images else 5)
    rows=listing(lib);assert len(rows)==4
    for id,title in rows:run(lib,'verify',id)
    rich=next(json.loads(run(lib,'show',id)) for id,title in rows if title.startswith('Deterministic Research Report 000001'))
    group=next(id for id,title in rows if title=='Same-key synthetic group article')
    personal=next(id for id,title in rows if title.startswith('Deterministic Research Report 000002'))
    assert len(rich['attachments'])==3 and len(rich['annotations'])==2
    pdf=next(x for x in rich['attachments'] if x['file_name']=='original.pdf')
    assert pdf['sha256']==expected['pdf_sha256']
    assert all(x['anchor']['geometry_status']=='normalized' for x in rich['annotations'])
    note=rich['notes'][0]
    assert note['resources'][0]['sha256']==expected['image_sha256']
    doc=json.loads(run(lib,'rich-note-show',rich['id'],note['id']))
    images=[b['content'] for b in doc['blocks'] if b['content']['kind']=='image']
    assert images
    if linked_images:
        assert len(images)==2
        exact=next(b for b in images if b['alt']=='Synthetic figure')
        wrong=next(b for b in images if b['alt']=='Wrong attachment figure')
        assert exact['resource_id']==wrong['resource_id']=='IMG00001'
        assert exact['source']['unit_id']==rich['id'] and exact['source']['attachment_id']==pdf['id']
        assert exact['source']['page']==1 and exact['source']['anchor']['rects']
        assert not wrong.get('source')
    runs=[r for b in doc['blocks'] for r in b['content'].get('content',[])]
    def base(r):return r['content'] if r['kind']=='formatted' else r
    refs=[base(r)['source'] for r in runs if base(r)['kind']=='citation']
    assert len(refs)==3,refs
    marked={base(r)['source']['label']:r.get('marks',{}) for r in runs if base(r)['kind']=='citation'}
    assert marked['related']['bold'] and marked['related']['italic']
    assert marked['group reference']['underline']
    assert {r['label']:r['unit_id'] for r in refs}=={'related':personal,'group reference':group,'exact annotation':rich['id']}
    ann_ref=next(r for r in refs if r['label']=='exact annotation')
    assert ann_ref['attachment_id']==pdf['id'] and ann_ref['page']==1 and ann_ref['anchor']['rects']
    assert 'wrong account' in note['text'] and 'wrong attachment' in note['text']
    notehtml=root/'note.html'
    run(lib,'rich-note-html',rich['id'],note['id'],notehtml)
    rendered=notehtml.read_text()
    assert 'Own synthetic note' in rendered and 'Synthetic figure' in rendered and '<img' in rendered
    if linked_images:
        assert '<figcaption>Synthetic figure<br><a class="source" href="lit://unit/'+rich['id']+'/attachment/'+pdf['id'] in rendered
        assert '<figcaption>Wrong attachment figure</figcaption>' in rendered

    org=json.loads(run(lib,'organization'))
    assert len(org['collections'])==4 and any(x['name']=='Empty folder' for x in org['collections'])
    pack=root/'independent.lit';run(lib,'export',rich['id'],pack)
    other=root/'recovered';run(other,'import',pack);run(other,'rebuild-index')
    run(other,'verify',rich['id'])
    restored=json.loads(run(other,'show',rich['id']))
    assert restored['attachments']==rich['attachments'] and restored['annotations']==rich['annotations'] and restored['notes']==rich['notes']
    repeat=json.loads(run(lib,'import-zotero',src,'--pdfium',a.pdfium))
    assert repeat['skipped_units']==4 and repeat['imported_collections']==0
    # A later native manual date edit must not be interpreted with Zotero's
    # normalized legacy source-date prefix grammar. Original source fields
    # are retained; only the reviewed native display field changes.
    source_extra=rich['metadata']['extra'].copy()
    assert source_extra.get('date')==rich['metadata']['date'],rich['metadata']['date']
    manual='2025-02-00 February 2025'
    patch=root/'manual-date-patch.json';preview=root/'manual-date-preview.json'
    patch.write_text(json.dumps({'date':manual}),encoding='utf-8')
    preview.write_text(run(lib,'metadata-preview',patch,rich['id']),encoding='utf-8')
    run(lib,'metadata-apply',preview,'--confirm')
    edited=json.loads(run(lib,'show',rich['id']))
    assert edited['metadata']['date']==manual and edited['metadata']['extra']==source_extra
    assert json.loads(run(lib,'export-bibliography','--format','csl-json',rich['id']))[0]['issued']=={'literal':manual}
    run(lib,'verify',rich['id'])
    verify_source()
    print(f'Actual CLI scoped rich migration + typed marked note citations and HTML/native image/native org/PDF geometry/verify/independent .lit rebuild/idempotence/source hashes PASS ({elapsed:.3f}s)')
    # Exact CSL JSON range/uncertainty and literal date round trip through actual native CLI.
    csl=root/'dates.json';csl.write_text(json.dumps([
       {'type':'book','title':'Own synthetic date range','publisher':'Synthetic Press','URL':'https://example.invalid/range','issued':{'date-parts':[[2022,11],[2023,2,3]],'circa':True}},
       {'type':'report','title':'Own synthetic literal date','publisher':'Synthetic Institute','issued':{'literal':'Spring 1999'}}
    ]))
    bibli=root/'bib';run(bibli,'import-bibliography',csl)
    ids=[i for i,t in listing(bibli)]
    result=json.loads(run(bibli,'export-bibliography','--format','csl-json',*ids))
    found={r['title']:r for r in result}
    assert found['Own synthetic date range']['issued']=={'date-parts':[[2022,11],[2023,2,3]],'circa':True}
    assert found['Own synthetic literal date']['issued']=={'literal':'Spring 1999'}
    csl2=root/'roundtrip.json';csl2.write_text(json.dumps(result));bib2=root/'bib2';run(bib2,'import-bibliography',csl2)
    again={r['title']:r for r in json.loads(run(bib2,'export-bibliography','--format','csl-json',*[i for i,t in listing(bib2)]))}
    for title in found:assert found[title]['issued']==again[title]['issued']
    print('Actual native CSL range/circa/literal dates exact import-export-reimport PASS')
