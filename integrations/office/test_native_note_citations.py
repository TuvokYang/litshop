#!/usr/bin/env python3
"""Actual native CSL note clusters -> managed DOCX/ODT -> real LibreOffice.

Pandoc creates independent local documents from test-authored Markdown only.
The adapter instruments exact text placeholders as persistent native anchors;
no user files, external resources, Word account or third-party network calls.
"""
import argparse
import hashlib
import json
import pathlib
import re
import subprocess
import tempfile
import zipfile
from xml.dom import Node, minidom

from apply_citations import apply, W, O, REL, WORD_REL, parse_xml

CT = 'http://schemas.openxmlformats.org/package/2006/content-types'
XMLNS = 'http://www.w3.org/2000/xmlns/'
PLACEHOLDERS = {'LIT_NOTE_FIRST':'lit:cite:first', 'LIT_NOTE_SECOND':'lit:cite:second', 'LIT_BIB':'lit:bibliography'}
MARKDOWN = '''First body.[^one]

Second body.[^two]

Unchanged body.[^three]

LIT_BIB

[^one]: LIT_NOTE_FIRST
[^two]: LIT_NOTE_SECOND
[^three]: Unchanged note content.
'''

def sha(path):return hashlib.sha256(path.read_bytes()).hexdigest()
def nodes(doc,ns,name):return list(doc.getElementsByTagNameNS(ns,name))
def text(node):return ''.join(n.data for n in node.childNodes if n.nodeType in (Node.TEXT_NODE,Node.CDATA_SECTION_NODE))
def xml(doc):return doc.toxml(encoding='utf-8')
def clone_zip(source,dest,replacements,new=None):
    with zipfile.ZipFile(source) as z,zipfile.ZipFile(dest,'w') as out:
        for info in z.infolist():out.writestr(info,replacements.get(info.filename,z.read(info)))
        for path,value in (new or {}).items():out.writestr(path,value,compress_type=zipfile.ZIP_DEFLATED)

def word_anchor(doc,token,key,identifier):
    matches=[x for x in nodes(doc,W,'t') if text(x)==token]
    assert len(matches)==1,(token,len(matches))
    run=matches[0].parentNode
    assert run.namespaceURI==W and run.localName=='r'
    assert len(nodes(run,W,'t'))==1
    sdt=doc.createElementNS(W,'w:sdt');props=doc.createElementNS(W,'w:sdtPr')
    sid=doc.createElementNS(W,'w:id');sid.setAttributeNS(W,'w:val',str(identifier));props.appendChild(sid)
    tag=doc.createElementNS(W,'w:tag');tag.setAttributeNS(W,'w:val',key);props.appendChild(tag)
    props.appendChild(doc.createElementNS(W,'w:richText'));sdt.appendChild(props)
    container=doc.createElementNS(W,'w:sdtContent');sdt.appendChild(container)
    parent=run.parentNode;parent.replaceChild(sdt,run);container.appendChild(run)

def instrument_docx(source,dest):
    with zipfile.ZipFile(source) as z:
        body=parse_xml(z.read('word/document.xml'));foot=parse_xml(z.read('word/footnotes.xml'));rels=parse_xml(z.read('word/_rels/document.xml.rels'));types=parse_xml(z.read('[Content_Types].xml'))
    word_anchor(foot,'LIT_NOTE_FIRST',PLACEHOLDERS['LIT_NOTE_FIRST'],101)
    word_anchor(foot,'LIT_NOTE_SECOND',PLACEHOLDERS['LIT_NOTE_SECOND'],102)
    word_anchor(body,'LIT_BIB',PLACEHOLDERS['LIT_BIB'],103)
    second=next(n for n in nodes(foot,W,'footnote') if any(text(x)=='LIT_NOTE_SECOND' for x in nodes(n,W,'t')))
    note_id=second.getAttributeNS(W,'id');assert int(note_id)!=2,'fixture note ID must differ from CSL note position'
    ref=next(n for n in nodes(body,W,'footnoteReference') if n.getAttributeNS(W,'id')==note_id)
    body.renameNode(ref,W,'w:endnoteReference')
    end=minidom.Document();root=end.createElementNS(W,'w:endnotes');end.appendChild(root)
    for attr in foot.documentElement.attributes.values():
        if attr.namespaceURI==XMLNS:root.setAttributeNS(XMLNS,attr.name,attr.value)
    for note in [n for n in nodes(foot,W,'footnote') if n.getAttributeNS(W,'type') in ('separator','continuationSeparator')]+[second]:
        copied=end.importNode(note,True);end.renameNode(copied,W,'w:endnote');root.appendChild(copied)
        for r in nodes(copied,W,'footnoteRef'):end.renameNode(r,W,'w:endnoteRef')
    second.parentNode.removeChild(second)
    link=rels.createElementNS(REL,'Relationship');link.setAttribute('Id','rIdLitEndnotes');link.setAttribute('Type',WORD_REL+'endnotes');link.setAttribute('Target','endnotes.xml');rels.documentElement.appendChild(link)
    override=types.createElementNS(CT,'Override');override.setAttribute('PartName','/word/endnotes.xml');override.setAttribute('ContentType','application/vnd.openxmlformats-officedocument.wordprocessingml.endnotes+xml');types.documentElement.appendChild(override)
    clone_zip(source,dest,{'word/document.xml':xml(body),'word/footnotes.xml':xml(foot),'word/_rels/document.xml.rels':xml(rels),'[Content_Types].xml':xml(types)},{'word/endnotes.xml':xml(end)})
    return note_id

def instrument_odt(source,dest):
    with zipfile.ZipFile(source) as z:doc=parse_xml(z.read('content.xml'))
    for token,key in PLACEHOLDERS.items():
        matches=[(p,n) for p in nodes(doc,O,'p') for n in p.childNodes if n.nodeType==Node.TEXT_NODE and n.data==token]
        assert len(matches)==1,(token,len(matches));p,n=matches[0]
        start=doc.createElementNS(O,'text:bookmark-start');start.setAttributeNS(O,'text:name',key);end=doc.createElementNS(O,'text:bookmark-end');end.setAttributeNS(O,'text:name',key)
        p.insertBefore(start,n);p.insertBefore(end,n.nextSibling)
        if token=='LIT_NOTE_SECOND':
            note=p.parentNode.parentNode;assert note.namespaceURI==O and note.localName=='note';note.setAttributeNS(O,'text:note-class','endnote')
    clone_zip(source,dest,{'content.xml':xml(doc)})

def assert_package(source,result,ext,expected):
    with zipfile.ZipFile(source) as a,zipfile.ZipFile(result) as z:
        assert set(a.namelist())==set(z.namelist())
        changed={'word/document.xml','word/footnotes.xml','word/endnotes.xml'} if ext=='docx' else {'content.xml'}
        for k in set(a.namelist())-changed:assert a.read(k)==z.read(k),k
        if ext=='docx':
            body=parse_xml(z.read('word/document.xml'));foot=parse_xml(z.read('word/footnotes.xml'));end=parse_xml(z.read('word/endnotes.xml'))
            old_body=parse_xml(a.read('word/document.xml'))
            for kind in ('footnoteReference','endnoteReference'):
                assert [n.getAttributeNS(W,'id') for n in nodes(body,W,kind)]==[n.getAttributeNS(W,'id') for n in nodes(old_body,W,kind)]
            for part,cluster in [(foot,'first'),(end,'second')]:
                tagged=[n for n in nodes(part,W,'sdt') if any(t.getAttributeNS(W,'val')=='lit:cite:'+cluster for t in nodes(n,W,'tag'))]
                assert len(tagged)==1
                assert ''.join(text(x) for x in nodes(tagged[0],W,'t'))==expected[cluster]
                assert nodes(tagged[0],W,'i'),'CSL title italic run missing'
            assert 'Unchanged note content.' in foot.toxml();assert 'Unchanged body.' in body.toxml()
        else:
            doc=parse_xml(z.read('content.xml'));original=parse_xml(a.read('content.xml'))
            assert [(n.getAttributeNS(O,'id'),n.getAttributeNS(O,'note-class')) for n in nodes(doc,O,'note')]==[(n.getAttributeNS(O,'id'),n.getAttributeNS(O,'note-class')) for n in nodes(original,O,'note')]
            for key in ('lit:cite:first','lit:cite:second','lit:bibliography'):
                assert len([n for n in nodes(doc,O,'bookmark-start') if n.getAttributeNS(O,'name')==key])==1
                assert len([n for n in nodes(doc,O,'bookmark-end') if n.getAttributeNS(O,'name')==key])==1
            assert 'Unchanged note content.' in doc.toxml();assert 'Unchanged body.' in doc.toxml()

def actual_pdf(soffice,profile,source,out,expected):
    import fitz
    pdf=out/(source.stem+'.pdf');pdf.unlink(missing_ok=True)
    subprocess.run([soffice,f'-env:UserInstallation={profile.as_uri()}','--headless','--convert-to','pdf','--outdir',str(out),str(source)],check=True,capture_output=True,timeout=90)
    assert pdf.is_file()
    with fitz.open(pdf) as d:
        plain=' '.join(' '.join(p.get_text() for p in d).split())
        spans=[s for p in d for b in p.get_text('dict')['blocks'] for line in b.get('lines',[]) for s in line['spans']]
        italic=' '.join(' '.join(s['text'] for s in spans if s['flags']&2 or any(x in s['font'].lower() for x in ('italic','oblique'))).split())
        for value in expected.values():assert ' '.join(value.split()) in plain,(value,plain)
        assert 'Unchanged body.' in plain and 'Unchanged note content.' in plain
        assert 'Independent Reference' in italic
        assert 'LIT_NOTE_' not in plain and 'LIT_BIB' not in plain
    return sha(pdf)

def run(exe,pandoc,soffice):
    with tempfile.TemporaryDirectory(prefix='lit-native-note-citations-') as d:
        root=pathlib.Path(d);library=root/'library'
        def cli(*args):return subprocess.check_output([exe,'--library',str(library),*map(str,args)],text=True,timeout=45)
        source=root/'item.json';source.write_text(json.dumps([{'title':'Independent Reference','type':'book','author':[{'family':'Doe','given':'Jane'}],'issued':{'date-parts':[[2024]]},'publisher':'Example Press','publisher-place':'Test City'}]),encoding='utf-8')
        unit=json.loads(cli('import-bibliography',source))[0];source_sha=sha(source)
        def render(revision,first,second):
            r=root/f'request-{revision}.json';r.write_text(json.dumps({'api_version':1,'document_id':'note-fixture','document_revision':revision,'style':'chicago-fullnotes','locale':'en-US','clusters':[{'id':'first','note_number':1,'items':[{'unit_id':unit,'locator':str(first),'label':'page'}]},{'id':'second','note_number':2,'items':[{'unit_id':unit,'locator':str(second),'label':'page'}]}]}),encoding='utf-8');v=json.loads(cli('csl-render',r));assert [c['note_number'] for c in v['clusters']]==[1,2]
            expected={x['id']:x['text']['plain'] for x in v['clusters']};expected['bibliography']=v['bibliography'][0]['text']['plain']
            assert f'Jane Doe, Independent Reference (Example Press, 2024), {first}.'==expected['first']
            assert f'Doe, Independent Reference, {second}.'==expected['second']
            return v,expected
        one,e1=render(1,12,14);two,e2=render(2,22,24)
        markdown=root/'fixture.md';markdown.write_text(MARKDOWN,encoding='utf-8');profile=root/'lo-profile';out=root/'pdf';out.mkdir();results=[]
        for ext,instrument in [('docx',instrument_docx),('odt',instrument_odt)]:
            base=root/f'pandoc.{ext}';subprocess.run([pandoc,str(markdown),'-o',str(base)],check=True,capture_output=True,timeout=60);base_hash=sha(base)
            original=root/f'original.{ext}';instrument(base,original);source_hash=sha(original)
            first=root/f'refresh-1.{ext}';second=root/f'refresh-2.{ext}'
            assert apply(original,first,one,'note-fixture',1,True)==3
            assert_package(original,first,ext,e1);assert sha(original)==source_hash and sha(base)==base_hash
            h1=actual_pdf(soffice,profile,first,out,e1)
            before=sha(first);assert apply(first,second,two,'note-fixture',2,True)==3;assert_package(first,second,ext,e2);assert sha(first)==before
            h2=actual_pdf(soffice,profile,second,out,e2)
            # Save the real office-opened file as the same document format,
            # then observe which native anchors the actual writer retained.
            saved=root/f'saved-{ext}';saved.mkdir();subprocess.run([soffice,f'-env:UserInstallation={profile.as_uri()}','--headless','--convert-to',ext,'--outdir',str(saved),str(second)],check=True,capture_output=True,timeout=90)
            reopened=saved/second.name;assert reopened.is_file();h3=actual_pdf(soffice,profile,reopened,out,e2)
            roundtrip=root/f'after-save-refresh.{ext}'
            try:count=apply(reopened,roundtrip,one,'note-fixture',1,True)
            except ValueError:retained=False
            else:
                retained=count==3
                if retained:actual_pdf(soffice,profile,roundtrip,out,e1)
            results.append({'format':ext,'native_note_clusters':2,'bibliography':1,'source_sha_unchanged':True,'actual_writer_pdf_first_sha256':h1,'actual_writer_pdf_refresh_sha256':h2,'actual_writer_save_reopen_pdf_sha256':h3,'actual_writer_save_retained_refreshable_all_anchors':retained,'managed_archive_refresh_verified':True})
        cli('verify',unit);assert sha(source)==source_sha
        print(json.dumps({'cli_sha256':sha(pathlib.Path(exe)),'actual_pandoc_fixture_generation':True,'actual_libreoffice_headless':True,'results':results},indent=2))

if __name__=='__main__':
    p=argparse.ArgumentParser(description=__doc__);p.add_argument('executable');p.add_argument('--pandoc',default='pandoc');p.add_argument('--soffice',default='soffice');a=p.parse_args();run(str(pathlib.Path(a.executable).resolve(strict=True)),a.pandoc,a.soffice)
