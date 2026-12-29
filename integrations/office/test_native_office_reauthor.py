#!/usr/bin/env python3
"""Actual native CSL and Writer same-format reopen/refresh proof.
A fresh ODT collapsed-cursor bookmark is saved by actual Writer first, then
promoted. DOCX uses ordinary tagged controls. Only synthetic isolated files.
"""
import argparse
import json
from pathlib import Path
import subprocess
import tempfile
from xml.dom import minidom
import zipfile
from apply_citations import apply, O, W
from test_headless_libreoffice import docx, odt, sha


def point_fixture(path):
    staged=path.with_name('paired.odt')
    odt(staged)
    with zipfile.ZipFile(staged) as src,zipfile.ZipFile(path,'w') as out:
        for info in src.infolist():
            raw=src.read(info)
            if info.filename=='content.xml':
                xml=minidom.parseString(raw)
                starts=xml.getElementsByTagNameNS(O,'bookmark-start')
                for start in list(starts):
                    end=start.nextSibling.nextSibling
                    assert end.localName=='bookmark-end'
                    start.parentNode.removeChild(start.nextSibling)
                    start.parentNode.removeChild(end)
                    xml.renameNode(start,O,'text:bookmark')
                    if start.getAttributeNS(O,'name')=='lit:cite:c1':
                        start.parentNode.appendChild(xml.createElementNS(O,'text:s'))
                        start.parentNode.appendChild(xml.createTextNode('following words.'))
                raw=xml.toxml(encoding='utf-8')
            out.writestr(info,raw)


def run(exe,soffice):
    with tempfile.TemporaryDirectory(prefix='lit-office-reauthor-') as d:
        root=Path(d);library=root/'library'
        def cli(*args):return subprocess.check_output([exe,'--library',str(library),*map(str,args)],text=True,timeout=45)
        cli('init')
        refs=root/'refs.json';refs.write_text(json.dumps([
            {'id':'a','title':'Alpha journal evidence','type':'article-journal','author':[{'family':'Doe','given':'Jane'}],'issued':{'date-parts':[[2024]]},'container-title':'Journal of Tests'},
            {'id':'b','title':'Beta book evidence','type':'book','author':[{'family':'Smith','given':'John'}],'issued':{'date-parts':[[2025]]},'publisher':'Synthetic Press'}
        ]),encoding='utf-8')
        ids=json.loads(cli('import-bibliography',refs));assert len(ids)==2
        def render(style,revision):
            request=root/'request.json'
            request.write_text(json.dumps({'api_version':1,'document_id':'reauthor-proof','document_revision':revision,'style':style,'locale':'en-US','clusters':[{'id':'c1','items':[{'unit_id':ids[0],'locator':'42','label':'page'},{'unit_id':ids[1]}]}]}))
            result=json.loads(cli('csl-render',request));assert set(result['unit_revisions'])==set(ids)
            return result
        apa=render('apa',7);ieee=render('ieee',8)
        assert apa['clusters'][0]['text']['plain']=='(Doe, 2024, p. 42; Smith, 2025)'
        assert ieee['clusters'][0]['text']['plain']=='[1, p. 42], [2]'
        profile=root/'profile'
        def save(source,folder,kind):
            folder.mkdir(exist_ok=True)
            command=[soffice,f'-env:UserInstallation={profile.as_uri()}','--headless','--convert-to',kind,'--outdir',str(folder),str(source)]
            proc=subprocess.run(command,check=True,capture_output=True,timeout=90)
            dest=folder/(source.stem+'.'+kind.split(':')[0])
            assert dest.exists(),(proc.stdout,proc.stderr)
            return dest
        def verify_text(source,expected,folder,ext):
            content=save(source,folder,'txt:Text').read_text(encoding='utf-8-sig')
            assert expected['clusters'][0]['text']['plain'] in content,content
            assert 'Alpha journal evidence' in content and 'Beta book evidence' in content
            assert 'Unchanged paragraph.' in content
            if ext=='odt':assert ' following words.' in content,repr(content)
            assert '[citation]' not in content and '[bibliography]' not in content
            return content
        for ext,fixture in [('odt',point_fixture),('docx',docx)]:
            original=root/('source.'+ext);fixture(original);original_digest=sha(original)
            # Real Writer first normalizes the original package. For ODT this
            # proves point markers survive ordinary Writer file save.
            source=save(original,root/'source-saved',ext);source_digest=sha(source)
            if ext=='odt':
                with zipfile.ZipFile(source) as z:
                    xml=minidom.parseString(z.read('content.xml'))
                    assert {n.getAttributeNS(O,'name') for n in xml.getElementsByTagNameNS(O,'bookmark')}=={'lit:cite:c1','lit:bibliography'}
            first=root/('apa.'+ext);assert apply(source,first,apa,'reauthor-proof',7,True)==2
            first_digest=sha(first);verify_text(first,apa,root/('txt-apa-'+ext),ext)
            opened=save(first,root/'apa-saved',ext);opened_digest=sha(opened)
            with zipfile.ZipFile(opened) as z:
                xml=minidom.parseString(z.read('content.xml' if ext=='odt' else 'word/document.xml'))
                if ext=='odt':
                    assert {n.getAttributeNS(O,'name') for n in xml.getElementsByTagNameNS(O,'bookmark-start')}=={'lit:cite:c1','lit:bibliography'}
                    assert {n.getAttributeNS(O,'name') for n in xml.getElementsByTagNameNS(O,'bookmark-end')}=={'lit:cite:c1','lit:bibliography'}
                else:assert {n.getAttributeNS(W,'val') for n in xml.getElementsByTagNameNS(W,'tag')}=={'lit:cite:c1','lit:bibliography'}
            second=root/('ieee.'+ext)
            assert apply(opened,second,ieee,'reauthor-proof',8,True)==2
            final=save(second,root/'final-saved',ext)
            actual=verify_text(final,ieee,root/('txt-ieee-'+ext),ext)
            assert apa['clusters'][0]['text']['plain'] not in actual
            assert sha(original)==original_digest and sha(source)==source_digest and sha(first)==first_digest and sha(opened)==opened_digest
            print(f'{ext.upper()} actual Writer save/reopen, APA→IEEE refresh, both references/bibliography/adjacent text intact; all source bytes unchanged')
        print('Exact native CLI SHA256',sha(Path(exe)))


if __name__=='__main__':
    parser=argparse.ArgumentParser(description=__doc__);parser.add_argument('exe');parser.add_argument('--soffice',default='soffice')
    args=parser.parse_args();run(str(Path(args.exe).resolve(strict=True)),args.soffice)
