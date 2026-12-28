#!/usr/bin/env python3
"""Real CLI bibliography import/export + citation render + LibreOffice package smoke test."""
import argparse,json,pathlib,tempfile,subprocess,zipfile
from xml.dom import minidom
from test_headless_libreoffice import docx,odt,sha
from apply_citations import apply,W,O,STYLE,FO

def run(exe,soffice):
    with tempfile.TemporaryDirectory(prefix='lit-office-native-') as t:
        root=pathlib.Path(t);library=root/'library'
        def run_cli(lib,*args):
            return subprocess.check_output([exe,'--library',str(lib),*map(str,args)],text=True)
        run_cli(library,'init')
        source=root/'reference.json'
        source.write_text(json.dumps([{'id':'external','citation-key':'Doe2024','title':'Example research','type':'article-journal','author':[{'family':'Doe','given':'Jane'}],'issued':{'date-parts':[[2024,1,2]]},'container-title':'Journal of Tests','volume':'12','issue':'3','page':'10-20','DOI':'HTTPS://doi.org/10.1234/EXAMPLE','keyword':'one;two'}]),encoding='utf-8')
        ids=json.loads(run_cli(library,'import-bibliography',source));assert len(ids)==1
        for fmt,ext in [('csl-json','json'),('ris','ris'),('bibtex','bib'),('endnote','enw')]:
            exported=root/f'exported.{ext}';exported.write_text(run_cli(library,'export-bibliography','--format',fmt,ids[0]),encoding='utf-8')
            if fmt=='bibtex':assert '@article{Doe2024,' in exported.read_text()
            out_library=root/f'library-{fmt}';run_cli(out_library,'init')
            imported=json.loads(run_cli(out_library,'import-bibliography',exported));assert len(imported)==1
            unit=json.loads(run_cli(out_library,'show',imported[0]));assert unit['title']=='Example research';assert unit['metadata']['doi']=='10.1234/example';assert unit['metadata']['creators']==['Jane Doe'];assert unit['metadata']['date'].startswith('2024');assert unit['metadata']['publication']=='Journal of Tests'
            print(f'Native {fmt} export/reimport preserves core bibliographic fields')
        request=root/'citation.json';request.write_text(json.dumps({'api_version':1,'document_id':'real-doc','document_revision':7,'style':'apa','locale':'en-US','clusters':[{'id':'c1','items':[{'unit_id':ids[0],'locator':'42','label':'page'}]}]}),encoding='utf-8')
        output=json.loads(run_cli(library,'csl-render',request));assert output['clusters'][0]['text']['plain']=='(Doe, 2024, p. 42)'
        dest=root/'txt';dest.mkdir();profile=root/'office-profile'
        for ext,fixture in [('docx',docx),('odt',odt)]:
            original=root/('source.'+ext);result=root/('rendered-'+ext+'.'+ext);fixture(original);original_hash=sha(original)
            assert apply(original,result,output,'real-doc',7)==2;assert sha(original)==original_hash
            subprocess.run([soffice,f'-env:UserInstallation={profile.as_uri()}','--headless','--convert-to','txt:Text','--outdir',str(dest),str(result)],check=True,capture_output=True,timeout=90)
            text=(dest/('rendered-'+ext+'.txt')).read_text(encoding='utf-8-sig')
            assert '(Doe, 2024, p. 42)' in text;assert 'Example research' in text;assert 'Unchanged paragraph.' in text
            print(f'Actual native CSL CLI output opened/exported in {ext.upper()} through real LibreOffice')
            # Native APA CSL bibliography uses journal/volume italics. Check
            # generated XML and actual rendered PDF font flags, not just text.
            with zipfile.ZipFile(result) as package:
                d=minidom.parseString(package.read('word/document.xml' if ext=='docx' else 'content.xml'))
                if ext=='docx':
                    assert d.getElementsByTagNameNS(W,'i'), 'No Word italic citation run'
                else:
                    assert any(p.getAttributeNS(FO,'font-style')=='italic' for p in d.getElementsByTagNameNS(STYLE,'text-properties')), 'No ODT italic citation style'
                    assert d.getElementsByTagNameNS(O,'span')
            try:import fitz
            except ImportError:print('PyMuPDF unavailable: actual PDF typography check skipped')
            else:
                subprocess.run([soffice,f'-env:UserInstallation={profile.as_uri()}','--headless','--convert-to','pdf','--outdir',str(dest),str(result)],check=True,capture_output=True,timeout=90)
                with fitz.open(dest/('rendered-'+ext+'.pdf')) as pdf:
                    spans=[span for page in pdf for block in page.get_text('dict')['blocks'] for line in block.get('lines',[]) for span in line['spans']]
                    italic=' '.join(span['text'] for span in spans if span['flags']&2 or any(t in span['font'].lower() for t in ('italic','oblique')))
                    assert 'Journal of Tests' in ' '.join(italic.split()), f'Actual {ext} PDF lacked native CSL journal italics'
                print(f'Actual LibreOffice-rendered {ext.upper()} PDF preserves native CSL journal italics')

if __name__=='__main__':
    p=argparse.ArgumentParser(description=__doc__);p.add_argument('executable');p.add_argument('--soffice',default='soffice');a=p.parse_args();run(a.executable,a.soffice)
