import hashlib
import tempfile
import unittest
from pathlib import Path
import zipfile
from xml.dom import minidom
from apply_citations import apply,W,O,OFFICE

def sample(text='(Doe, 2024)'):
    return {'api_version':1,'document_id':'fixture','document_revision':1,'clusters':[{'id':'a','text':{'plain':text}}],'bibliography':[{'text':{'plain':'Entry A'}},{'text':{'plain':'Entry B'}}]}
class OfficeFixture(unittest.TestCase):
    def test_word_split_marker_and_repeatable_tag(self):
        with tempfile.TemporaryDirectory() as tmp:
            a,b,c=[Path(tmp)/x for x in ('a.docx','b.docx','c.docx')]
            with zipfile.ZipFile(a,'w') as z:
                z.writestr('word/document.xml',f'''<w:document xmlns:w="{W}"><w:body><w:p><w:r><w:t>Prefix {{{{lit:</w:t></w:r><w:r><w:t>cite:a}}}} suffix</w:t></w:r></w:p><w:p><w:sdt><w:sdtPr><w:tag w:val="lit:bibliography"/></w:sdtPr><w:sdtContent><w:r><w:t>old</w:t></w:r></w:sdtContent></w:sdt></w:p></w:body></w:document>''')
                z.writestr('word/media/unchanged.bin',b'x')
            original=hashlib.sha256(a.read_bytes()).digest();self.assertEqual(apply(a,b,sample(),'fixture',1),2)
            with zipfile.ZipFile(b) as z:
                xml=z.read('word/document.xml');self.assertIn(b'(Doe, 2024)',xml);self.assertIn(b'Entry A',xml);self.assertIn(b'Entry B',xml);self.assertIn(b'w:br',xml);self.assertEqual(z.read('word/media/unchanged.bin'),b'x');minidom.parseString(xml)
            self.assertEqual(hashlib.sha256(a.read_bytes()).digest(),original);self.assertEqual(apply(b,c,sample()),1)
            with zipfile.ZipFile(c) as z:self.assertEqual(z.read('word/document.xml').count(b'<w:br'),1)
            with self.assertRaises(ValueError):apply(a,Path(tmp)/'bad.docx',sample(),'fixture',2)
    def test_odt_persistent_bookmark(self):
        with tempfile.TemporaryDirectory() as tmp:
            a,b,c=[Path(tmp)/x for x in ('a.odt','b.odt','c.odt')]
            with zipfile.ZipFile(a,'w') as z:
                z.writestr('mimetype','application/vnd.oasis.opendocument.text',compress_type=zipfile.ZIP_STORED)
                z.writestr('content.xml',f'''<r xmlns:text="{O}"><text:p>Before <text:bookmark-start text:name="lit:cite:a"/>old<text:bookmark-end text:name="lit:cite:a"/> after</text:p></r>''')
            self.assertEqual(apply(a,b,sample('First')),1);self.assertEqual(apply(b,c,sample('Second')),1)
            with zipfile.ZipFile(c) as z:self.assertIn(b'Second',z.read('content.xml'));self.assertNotIn(b'First',z.read('content.xml'));self.assertEqual(z.infolist()[0].filename,'mimetype')
    def test_odt_point_bookmark_promotes_and_refreshes_exact_range(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp=Path(tmp);a,b,c=[tmp/x for x in ('a.odt','b.odt','c.odt')]
            value=sample('First');value['bibliography']=[{'text':{'plain':'Rich title','html':'<i>Rich title</i>'}}]
            def package(path,body):
                with zipfile.ZipFile(path,'w') as z:
                    z.writestr('content.xml',f'<o:document-content xmlns:o="{OFFICE}" xmlns:t="{O}"><o:body><o:text>{body}</o:text></o:body></o:document-content>')
            body='<t:p>Before <t:bookmark xml:id="native1" t:name="lit:cite:a"/> after</t:p><t:p><t:bookmark t:name="lit:bibliography"/></t:p>'
            package(a,body);original=hashlib.sha256(a.read_bytes()).digest()
            self.assertEqual(apply(a,b,value,'fixture',1,True),2)
            with zipfile.ZipFile(b) as z:
                d=minidom.parseString(z.read('content.xml'))
                self.assertFalse(d.getElementsByTagNameNS(O,'bookmark'))
                starts=d.getElementsByTagNameNS(O,'bookmark-start');ends=d.getElementsByTagNameNS(O,'bookmark-end')
                self.assertEqual([n.getAttributeNS(O,'name') for n in starts],['lit:cite:a','lit:bibliography'])
                self.assertEqual(starts[0].getAttribute('xml:id'),'native1')
                self.assertEqual([n.getAttributeNS(O,'name') for n in ends],['lit:cite:a','lit:bibliography'])
                self.assertIn(b'Before ',z.read('content.xml'));self.assertIn(b' after',z.read('content.xml'))
                self.assertTrue(d.getElementsByTagNameNS(O,'span'))
            value['clusters'][0]['text']={'plain':'Second'}
            self.assertEqual(apply(b,c,value,'fixture',1,True),2)
            with zipfile.ZipFile(c) as z:
                xml=z.read('content.xml');self.assertIn(b'Second',xml);self.assertNotIn(b'First',xml)
            self.assertEqual(hashlib.sha256(a.read_bytes()).digest(),original)
            point='<t:bookmark t:name="lit:cite:a"/>'
            bad=[f'<t:p>{point}{point}</t:p>',f'<t:p>{point}<t:bookmark-start t:name="lit:cite:a"/>old<t:bookmark-end t:name="lit:cite:a"/></t:p>',f'<t:p><t:span>{point}</t:span></t:p>',f'<t:p><t:bookmark t:name="lit:cite:a">bad</t:bookmark></t:p>']
            for i,markup in enumerate(bad):
                src=tmp/f'bad-{i}.odt';out=tmp/f'bad-result-{i}.odt';package(src,markup);before=src.read_bytes()
                with self.assertRaises(ValueError):apply(src,out,value)
                self.assertEqual(src.read_bytes(),before);self.assertFalse(out.exists())
    def test_rich_inline_runs_and_rejection(self):
        from test_headless_libreoffice import docx,odt
        from apply_citations import STYLE,FO
        with tempfile.TemporaryDirectory() as tmp:
            tmp=Path(tmp)
            rich=sample()
            rich['clusters'][0]['id']='c1'
            rich['bibliography']=[{'text':{'plain':'Journal Title, 12. x2','html':'<i>Journal Title</i>, <b>12</b>. x<sup>2</sup>'}}]
            plain=sample();plain['clusters'][0]['id']='c1';plain['bibliography']=[{'text':{'plain':'New plain bibliography','html':'New plain bibliography'}}]
            for ext,fixture,entry in [('docx',docx,'word/document.xml'),('odt',odt,'content.xml')]:
                src=tmp/('rich-source.'+ext);result=tmp/('rich-result.'+ext);second=tmp/('rich-second.'+ext);fixture(src)
                self.assertEqual(apply(src,result,rich),2)
                with zipfile.ZipFile(result) as z:
                    xml=z.read(entry);d=minidom.parseString(xml)
                    if ext=='docx':
                        self.assertTrue(d.getElementsByTagNameNS(W,'i'));self.assertTrue(d.getElementsByTagNameNS(W,'b'));self.assertTrue(d.getElementsByTagNameNS(W,'vertAlign'))
                    else:
                        props=d.getElementsByTagNameNS(STYLE,'text-properties')
                        self.assertTrue(any(p.getAttributeNS(FO,'font-style')=='italic' for p in props));self.assertTrue(any(p.getAttributeNS(FO,'font-weight')=='bold' for p in props));self.assertTrue(any(p.getAttributeNS(STYLE,'text-position').startswith('super') for p in props));self.assertTrue(d.getElementsByTagNameNS(O,'span'))
                self.assertEqual(apply(result,second,plain),2)
                with zipfile.ZipFile(second) as z:
                    xml=z.read(entry);d=minidom.parseString(xml)
                    self.assertIn(b'New plain bibliography',xml)
                    if ext=='docx':self.assertFalse(d.getElementsByTagNameNS(W,'i'));self.assertFalse(d.getElementsByTagNameNS(W,'b'))
                    else:self.assertFalse(d.getElementsByTagNameNS(O,'span'))
                for bad_html in ['<script>Journal Title, 12. x2</script>','<i>Wrong text</i>','<i x="foo">Journal Title, 12. x2</i>']:
                    bad=sample();bad['clusters'][0]['id']='c1';bad['bibliography']=[{'text':{'plain':'Journal Title, 12. x2','html':bad_html}}]
                    invalid=tmp/('invalid.'+ext)
                    with self.assertRaises(ValueError):apply(src,invalid,bad)
                    self.assertFalse(invalid.exists())
    def test_alternate_namespace_prefixes_and_utf16_dtd(self):
        from apply_citations import parse_xml,OFFICE
        with self.assertRaises(ValueError):parse_xml('<?xml version="1.0" encoding="UTF-16"?><!DOCTYPE x [<!ENTITY a "expanded">]><x>&a;</x>'.encode('utf-16'))
        with tempfile.TemporaryDirectory() as tmp:
            tmp=Path(tmp);value=sample();value['bibliography']=[{'text':{'plain':'Styled journal','html':'<i>Styled journal</i>'}}]
            a,b=tmp/'a.docx',tmp/'b.docx'
            with zipfile.ZipFile(a,'w') as z:z.writestr('word/document.xml',f'<wml:document xmlns:wml="{W}"><wml:body><wml:p><wml:sdt><wml:sdtPr><wml:tag wml:val="lit:bibliography"/></wml:sdtPr><wml:sdtContent><wml:r><wml:t>old</wml:t></wml:r></wml:sdtContent></wml:sdt></wml:p></wml:body></wml:document>')
            self.assertEqual(apply(a,b,value),1)
            with zipfile.ZipFile(b) as z:self.assertTrue(minidom.parseString(z.read('word/document.xml')).getElementsByTagNameNS(W,'i'))
            a,b=tmp/'a.odt',tmp/'b.odt'
            with zipfile.ZipFile(a,'w') as z:z.writestr('content.xml',f'<o:document-content xmlns:o="{OFFICE}" xmlns:t="{O}"><o:body><o:text><t:p><t:bookmark-start t:name="lit:bibliography"/>old<t:bookmark-end t:name="lit:bibliography"/></t:p></o:text></o:body></o:document-content>')
            self.assertEqual(apply(a,b,value),1)
            with zipfile.ZipFile(b) as z:self.assertTrue(minidom.parseString(z.read('content.xml')).getElementsByTagNameNS(O,'span'))
    def test_word_linked_note_boundary_and_strict_anchor_fail_closed(self):
        from apply_citations import REL,WORD_REL
        def package(path,target='notes-custom.xml',mode='',note_id='9',protected=False,body_marker=False):
            marker='<w:r><w:t>{{lit:</w:t></w:r>' if body_marker else ''
            tail='<w:r><w:t>cite:a}}</w:t></w:r>' if body_marker else ''
            body=f'<w:document xmlns:w="{W}"><w:body><w:p>{marker}<w:r><w:footnoteReference w:id="9"/></w:r>{tail}</w:p></w:body></w:document>'
            relationship=f'<Relationships xmlns="{REL}"><Relationship Id="r4" Type="{WORD_REL}footnotes" Target="{target}" TargetMode="{mode}"/></Relationships>'
            ref='<w:footnoteRef/>' if protected else ''
            tagged=f'<w:sdt><w:sdtPr><w:tag w:val="lit:cite:a"/></w:sdtPr><w:sdtContent><w:r>{ref}<w:t>old first note</w:t></w:r></w:sdtContent></w:sdt>' if not body_marker else '<w:r><w:t>Unrelated note</w:t></w:r>'
            notes=f'<w:footnotes xmlns:w="{W}"><w:footnote w:id="{note_id}"><w:p>{tagged}</w:p></w:footnote><w:footnote w:id="10"><w:p><w:sdt><w:sdtPr><w:tag w:val="lit:cite:a"/></w:sdtPr><w:sdtContent><w:r><w:t>Orphan keep</w:t></w:r></w:sdtContent></w:sdt></w:p></w:footnote></w:footnotes>'
            with zipfile.ZipFile(path,'w') as z:
                z.writestr('word/document.xml',body);z.writestr('word/_rels/document.xml.rels',relationship);z.writestr('word/notes-custom.xml',notes);z.writestr('word/media/unchanged.bin',b'separate source')
        with tempfile.TemporaryDirectory() as tmp:
            tmp=Path(tmp);v=sample();v['clusters'][0]['note_number']=1;v['bibliography']=[]
            good=tmp/'good.docx';out=tmp/'out.docx';package(good);sha_before=hashlib.sha256(good.read_bytes()).digest()
            self.assertEqual(apply(good,out,v,'fixture',1,True),1);self.assertEqual(hashlib.sha256(good.read_bytes()).digest(),sha_before)
            with zipfile.ZipFile(out) as z,zipfile.ZipFile(good) as src:
                self.assertEqual(z.read('word/document.xml'),src.read('word/document.xml'));self.assertEqual(z.read('word/_rels/document.xml.rels'),src.read('word/_rels/document.xml.rels'));self.assertEqual(z.read('word/media/unchanged.bin'),b'separate source')
                doc=minidom.parseString(z.read('word/notes-custom.xml'));notes=doc.getElementsByTagNameNS(W,'footnote')
                self.assertIn('(Doe, 2024)',notes[0].toxml());self.assertIn('Orphan keep',notes[1].toxml())
            for num,kwargs in enumerate([{'target':'https://example.invalid/notes.xml','mode':'External'},{'target':'../notes-custom.xml'},{'note_id':'8'},{'protected':True},{'body_marker':True}]):
                a=tmp/f'bad-{num}.docx';b=tmp/f'failed-{num}.docx';package(a,**kwargs);h=hashlib.sha256(a.read_bytes()).digest()
                with self.assertRaises(ValueError):apply(a,b,v,'fixture',1,True)
                self.assertFalse(b.exists());self.assertEqual(hashlib.sha256(a.read_bytes()).digest(),h)
            missing=sample();missing['clusters']=[{'id':'missing','note_number':1,'text':{'plain':'not present'}},{'id':'a','note_number':1,'text':{'plain':'current'}}];missing['bibliography']=[]
            with self.assertRaises(ValueError):apply(good,tmp/'missing.docx',missing,'fixture',1,True)
            self.assertFalse((tmp/'missing.docx').exists())
            duplicate=tmp/'duplicate.docx'
            with zipfile.ZipFile(good) as src,zipfile.ZipFile(duplicate,'w') as dest:
                for info in src.infolist():
                    data=src.read(info)
                    if info.filename=='word/document.xml':data=data.replace(b'</w:p>',b'<w:r><w:footnoteReference w:id="10"/></w:r></w:p>',1)
                    dest.writestr(info,data)
            with self.assertRaisesRegex(ValueError,'Ambiguous duplicate'):apply(duplicate,tmp/'duplicate-result.docx',v,'fixture',1,True)
            self.assertFalse((tmp/'duplicate-result.docx').exists())
    def test_odt_marker_cannot_cross_note_anchor(self):
        from apply_citations import OFFICE
        with tempfile.TemporaryDirectory() as t:
            a,b=Path(t)/'source.odt',Path(t)/'result.odt';v=sample();v['clusters'][0]['note_number']=1;v['bibliography']=[]
            with zipfile.ZipFile(a,'w') as z:z.writestr('content.xml',f'<office:document-content xmlns:office="{OFFICE}" xmlns:text="{O}"><office:body><office:text><text:p>{{{{lit:<text:note text:id="n1" text:note-class="footnote"><text:note-citation>1</text:note-citation><text:note-body><text:p>Unchanged note</text:p></text:note-body></text:note>cite:a}}}}</text:p></office:text></office:body></office:document-content>')
            h=hashlib.sha256(a.read_bytes()).digest()
            with self.assertRaises(ValueError):apply(a,b,v,'fixture',1,True)
            self.assertFalse(b.exists());self.assertEqual(hashlib.sha256(a.read_bytes()).digest(),h)
if __name__=='__main__':unittest.main()
