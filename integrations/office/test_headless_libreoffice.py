"""Real headless LibreOffice source-file compatibility test, no user account.
Creates valid minimal DOCX/ODT, applies Lit native citation output using the
production offline adapter, and uses actual soffice to open/save the results.
A missing soffice binary is reported as skipped, not a successful runtime test.
"""
import hashlib
from pathlib import Path
import shutil,subprocess,tempfile,unittest,zipfile
from apply_citations import apply,W,O

NS_O='urn:oasis:names:tc:opendocument:xmlns:office:1.0'

def sha(path):return hashlib.sha256(path.read_bytes()).hexdigest()
def docx(path):
    with zipfile.ZipFile(path,'w',compression=zipfile.ZIP_DEFLATED) as z:
        z.writestr('[Content_Types].xml','''<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>''')
        z.writestr('_rels/.rels','''<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>''')
        z.writestr('word/document.xml',f'''<?xml version="1.0" encoding="UTF-8"?><w:document xmlns:w="{W}"><w:body><w:p><w:r><w:t xml:space="preserve">Body text </w:t></w:r><w:sdt><w:sdtPr><w:id w:val="101"/><w:tag w:val="lit:cite:c1"/><w:text/></w:sdtPr><w:sdtContent><w:r><w:t>[citation]</w:t></w:r></w:sdtContent></w:sdt></w:p><w:p><w:r><w:t>Unchanged paragraph.</w:t></w:r></w:p><w:p><w:sdt><w:sdtPr><w:id w:val="102"/><w:tag w:val="lit:bibliography"/><w:richText/></w:sdtPr><w:sdtContent><w:r><w:t>[bibliography]</w:t></w:r></w:sdtContent></w:sdt></w:p><w:sectPr/></w:body></w:document>''')
def odt(path):
    with zipfile.ZipFile(path,'w',compression=zipfile.ZIP_DEFLATED) as z:
        z.writestr('mimetype','application/vnd.oasis.opendocument.text',compress_type=zipfile.ZIP_STORED)
        z.writestr('META-INF/manifest.xml','''<?xml version="1.0" encoding="UTF-8"?><manifest:manifest xmlns:manifest="urn:oasis:names:tc:opendocument:xmlns:manifest:1.0" manifest:version="1.3"><manifest:file-entry manifest:full-path="/" manifest:media-type="application/vnd.oasis.opendocument.text" manifest:version="1.3"/><manifest:file-entry manifest:full-path="content.xml" manifest:media-type="text/xml"/></manifest:manifest>''')
        z.writestr('content.xml',f'''<?xml version="1.0" encoding="UTF-8"?><office:document-content xmlns:office="{NS_O}" xmlns:text="{O}" office:version="1.3"><office:body><office:text><text:p>Body text <text:bookmark-start text:name="lit:cite:c1"/>[citation]<text:bookmark-end text:name="lit:cite:c1"/></text:p><text:p>Unchanged paragraph.</text:p><text:p><text:bookmark-start text:name="lit:bibliography"/>[bibliography]<text:bookmark-end text:name="lit:bibliography"/></text:p></office:text></office:body></office:document-content>''')

class ActualLibreOffice(unittest.TestCase):
    @unittest.skipUnless(shutil.which('soffice'),'headless LibreOffice executable unavailable')
    def test_docx_odt_open_save_roundtrip(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp=Path(tmp);out=tmp/'out';out.mkdir();profile=tmp/'profile';value={'api_version':1,'document_id':'fixture-doc','document_revision':3,'clusters':[{'id':'c1','text':{'plain':'(Doe, 2024)'}}],'bibliography':[{'text':{'plain':'Doe, J. (2024). An example paper.'}},{'text':{'plain':'Other, A. (2023). Another example.'}}]}
            for ext,fixture in [('docx',docx),('odt',odt)]:
                original=tmp/f'original.{ext}';result=tmp/f'rendered-{ext}.{ext}';fixture(original);original_hash=sha(original)
                self.assertEqual(apply(original,result,value,'fixture-doc',3),2);self.assertEqual(sha(original),original_hash)
                proc=subprocess.run(['soffice',f'-env:UserInstallation={profile.as_uri()}','--headless','--convert-to','txt:Text','--outdir',str(out),str(result)],capture_output=True,text=True,timeout=90)
                actual=out/f'rendered-{ext}.txt';self.assertEqual(proc.returncode,0,proc.stderr);self.assertTrue(actual.exists(),proc.stdout+proc.stderr)
                text=actual.read_text(encoding='utf-8-sig');self.assertIn('(Doe, 2024)',text);self.assertIn('Doe, J. (2024). An example paper.',text);self.assertIn('Other, A. (2023). Another example.',text);self.assertIn('Unchanged paragraph.',text)
                self.assertNotIn('[citation]',text);self.assertNotIn('[bibliography]',text)
                print(f'Actual LibreOffice headless parsed and exported the Lit-edited {ext.upper()} document successfully')
if __name__=='__main__':unittest.main(verbosity=2)
