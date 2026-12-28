"""Self-authored complex Word field fixtures; unit doubles are not native proof.
Optional --cli/--pandoc/--soffice invokes actual importer/render/Writer only.
"""
import argparse, copy, json, sqlite3, subprocess, sys, tempfile, unittest, zipfile
from pathlib import Path
from xml.sax.saxutils import escape
from apply_citations import W,REL,WORD_REL,apply,parse_xml,descendants
from migrate_zotero_docx import inspect,convert,digest,call_cli
from test_native_note_citations import clone_zip, instrument_docx
P='https://zotero.org/users/local/LOCALKEY/items/SAMEKEY1'
P2='https://zotero.org/users/42/items/SAMEKEY1'
G='https://zotero.org/groups/99/items/SAMEKEY1'

def citation(items):return ' ADDIN ZOTERO_ITEM CSL_CITATION '+json.dumps({'citationID':'legacy-fixture','properties':{'formattedCitation':'old','plainCitation':'old','noteIndex':0},'citationItems':items})
def field(instruction,display='old citation'):
    # Real Word-style complex field sequence, split within the keyword and JSON.
    parts=(instruction[:12],instruction[12:35],instruction[35:])
    return '<w:r><w:fldChar w:fldCharType="begin"/></w:r>'+''.join(f'<w:r><w:instrText xml:space="preserve">{escape(x)}</w:instrText></w:r>' for x in parts)+'<w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>'+escape(display)+'</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r>'
def item(uri,**opts):return {'id':123,'uris':[uri] if isinstance(uri,str) else uri,'itemData':{'title':'Ignored embedded itemData'},**opts}
BODY=field(citation([item([P,P2],locator='42',label='page'),item(G)]))
FOOT=field(citation([item(G,locator='7',label='page')]))
END=field(citation([item(P,locator='9',label='page')]))
BIB=field(' ADDIN ZOTERO_BIBL {"uncited":[],"omitted":[],"custom":[]} CSL_BIBLIOGRAPHY','old bibliography')

def package(path,body=BODY,foot=FOOT,end=END,bib=BIB,target='footnotes.xml',mode=''):
    main=f'<w:document xmlns:w="{W}"><w:body><w:p><w:r><w:t>Body before </w:t></w:r>{body}<w:r><w:t> body after</w:t></w:r><w:r><w:footnoteReference w:id="51"/></w:r></w:p><w:p><w:r><w:endnoteReference w:id="73"/></w:r></w:p><w:p>{bib}</w:p></w:body></w:document>'
    rel=f'<Relationships xmlns="{REL}"><Relationship Id="r1" Type="{WORD_REL}footnotes" Target="{target}" TargetMode="{mode}"/><Relationship Id="r2" Type="{WORD_REL}endnotes" Target="endnotes.xml"/></Relationships>'
    footxml=f'<w:footnotes xmlns:w="{W}"><w:footnote w:id="51"><w:p><w:r><w:t>Foot before</w:t></w:r>{foot}</w:p></w:footnote></w:footnotes>'
    endxml=f'<w:endnotes xmlns:w="{W}"><w:endnote w:id="73"><w:p>{end}<w:r><w:t>End after</w:t></w:r></w:p></w:endnote></w:endnotes>'
    with zipfile.ZipFile(path,'w') as z:
        for k,v in {'word/document.xml':main,'word/_rels/document.xml.rels':rel,'word/footnotes.xml':footxml,'word/endnotes.xml':endxml,'word/media/unchanged.bin':'untouched'}.items():z.writestr(k,v)

def mock_resolve(req):
    results=[]
    for uris in req['items']:
        targets={'personal' if u in (P,P2) else 'group' if u==G else 'unknown' for u in uris}
        if len(targets)!=1 or 'unknown' in targets:results.append({'status':'unavailable_or_conflicting_scope'});continue
        t=next(iter(targets));results.append({'status':'resolved','unit':{'unit_id':t,'revision':1,'title':t}})
    return {'api_version':1,'source_sha256':'a'*64,'source_wal_sha256':None,'items':results}
def mock_render(req):
    return {'api_version':1,'document_id':req['document_id'],'document_revision':req['document_revision'],'clusters':[{'id':c['id'],'note_number':c['note_number'],'text':{'plain':','.join(x['unit_id'] for x in c['items'])}} for c in req['clusters']],'bibliography':[{'text':{'plain':'personal; group'}}],'unit_revisions':{'personal':1,'group':1}}
class MigrationTests(unittest.TestCase):
    def test_review_native_anchors_and_stale(self):
        with tempfile.TemporaryDirectory() as d:
            root=Path(d);src=root/'source.docx';out=root/'out.docx';package(src);before=digest(src)
            review,_,_=inspect(src,'apa',mock_resolve);req=review['request'];self.assertEqual([x['note_number'] for x in req['clusters']],[None,1,2]);self.assertEqual(req['clusters'][0]['items'],[{'unit_id':'personal','locator':'42','label':'page'},{'unit_id':'group'}]);self.assertNotIn('LOCALKEY',json.dumps(review));self.assertEqual(convert(src,out,review,'apa',mock_resolve,mock_render),4)
            self.assertEqual(digest(src),before)
            with zipfile.ZipFile(out) as z:
                self.assertEqual(z.read('word/media/unchanged.bin'),b'untouched');doc=z.read('word/document.xml');self.assertIn(b'Body before',doc);self.assertIn(b'body after',doc);self.assertNotIn(b'ZOTERO_',doc)
                self.assertIn(b'lit:cite:migrated-00002',z.read('word/footnotes.xml'));self.assertIn(b'lit:cite:migrated-00003',z.read('word/endnotes.xml'))
            with self.assertRaises(ValueError):convert(src,out,review,'apa',mock_resolve,mock_render)
            stale=copy.deepcopy(review);stale['source_db_sha256']='b'*64
            with self.assertRaises(ValueError):convert(src,root/'stale.docx',stale,'apa',mock_resolve,mock_render)
            def stale_render(req):return {**mock_render(req),'unit_revisions':{'personal':2,'group':1}}
            with self.assertRaises(ValueError):convert(src,root/'stale-render.docx',review,'apa',mock_resolve,stale_render)
            self.assertFalse((root/'stale-render.docx').exists())
    def test_fail_closed(self):
        with tempfile.TemporaryDirectory() as d:
            root=Path(d);src=root/'source.docx'
            for body in (field(citation([item('https://zotero.org/users/43/items/SAMEKEY1')])),field(citation([item([P,G])]))):
                package(src,body=body);review,_,_=inspect(src,'apa',mock_resolve);self.assertTrue(review['issues']);self.assertIsNone(review['request']);self.assertRaises(ValueError,convert,src,root/'no.docx',review,'apa',mock_resolve,mock_render)
            for body in (field(citation([item(P,prefix='see ')])),field(citation([item(P,**{'suppress-author':True})])),BODY.replace('<w:fldChar w:fldCharType="end"/>','<w:t>incomplete</w:t>'),BODY.replace('<w:fldChar w:fldCharType="separate"/>','<w:fldChar w:fldCharType="begin"/>')):
                package(src,body=body);self.assertRaises(ValueError,inspect,src,'apa',mock_resolve)
            package(src,target='https://outside.invalid/notes.xml',mode='External');self.assertRaises(ValueError,inspect,src,'apa',mock_resolve)
            package(src,bib=field(' ADDIN ZOTERO_BIBL {"uncited":["unsafe"],"omitted":[],"custom":[]} CSL_BIBLIOGRAPHY'));self.assertRaises(ValueError,inspect,src,'apa',mock_resolve)
            self.assertFalse((root/'no.docx').exists())

def native_fixture(source):
    with sqlite3.connect(source) as db:
        db.executescript("""CREATE TABLE libraries(libraryID INTEGER,type TEXT);INSERT INTO libraries VALUES(1,'user'),(2,'group');
CREATE TABLE groups(groupID INTEGER,libraryID INTEGER);INSERT INTO groups VALUES(99,2);
CREATE TABLE settings(setting TEXT,key TEXT,value TEXT);INSERT INTO settings VALUES('account','userID','42'),('account','localUserKey','LOCALKEY');
CREATE TABLE items(itemID INTEGER,libraryID INTEGER,itemTypeID INTEGER,key TEXT);INSERT INTO items VALUES(1,1,1,'SAMEKEY1'),(2,2,1,'SAMEKEY1');
CREATE TABLE itemTypes(itemTypeID INTEGER,typeName TEXT);INSERT INTO itemTypes VALUES(1,'book');
CREATE TABLE fields(fieldID INTEGER,fieldName TEXT);INSERT INTO fields VALUES(1,'title'),(2,'date'),(3,'publisher');
CREATE TABLE itemDataValues(valueID INTEGER,value TEXT);INSERT INTO itemDataValues VALUES(1,'Personal Fixture'),(2,'Group Fixture'),(3,'2024'),(4,'2025'),(5,'Synthetic Press');
CREATE TABLE itemData(itemID INTEGER,fieldID INTEGER,valueID INTEGER);INSERT INTO itemData VALUES(1,1,1),(2,1,2),(1,2,3),(2,2,4),(1,3,5),(2,3,5);
CREATE TABLE creators(creatorID INTEGER,firstName TEXT,lastName TEXT,fieldMode INTEGER);INSERT INTO creators VALUES(1,'Jane','Doe',0),(2,'John','Smith',0);
CREATE TABLE itemCreators(itemID INTEGER,creatorID INTEGER,creatorTypeID INTEGER,orderIndex INTEGER);INSERT INTO itemCreators VALUES(1,1,1,0),(2,2,1,0);
CREATE TABLE creatorTypes(creatorTypeID INTEGER,creatorType TEXT);INSERT INTO creatorTypes VALUES(1,'author');""")

def native_run(exe,pandoc,soffice):
    import fitz
    with tempfile.TemporaryDirectory(prefix='lit-native-manuscript-') as d:
        root=Path(d);db=root/'zotero.sqlite';native_fixture(db)
        pdf=root/'storage'/'PDF00001'/'original.pdf';pdf.parent.mkdir(parents=True)
        with fitz.open() as authored:
            page=authored.new_page();page.insert_text((72,72),'Self-authored reference fixture');authored.save(pdf)
        pdfhash=digest(pdf)
        with sqlite3.connect(db) as c:
            c.executescript("INSERT INTO itemTypes VALUES(2,'attachment'),(3,'annotation');INSERT INTO items VALUES(3,1,2,'PDF00001'),(4,1,3,'ANN00001');CREATE TABLE itemAttachments(itemID INTEGER,parentItemID INTEGER,path TEXT,contentType TEXT,linkMode INTEGER);INSERT INTO itemAttachments VALUES(3,1,'storage:original.pdf','application/pdf',0);CREATE TABLE itemAnnotations(itemID INTEGER,parentItemID INTEGER,type INTEGER,text TEXT,comment TEXT,color TEXT,position TEXT);INSERT INTO itemAnnotations VALUES(4,3,1,'Self-authored evidence','Separate annotation','#abcdef','{\"pageIndex\":0,\"rects\":[]}');")
        dbhash=digest(db);lib=root/'native';lib.mkdir()
        def cli(l,*args):return subprocess.check_output([exe,'--library',str(l),*map(str,args)],text=True,timeout=120)
        cli(lib,'init');report=json.loads(cli(lib,'import-zotero',db));assert report['imported_units']==2 and report['attachments']==1 and report['annotations']==1,report
        # Use genuine Pandoc document structure, then independent hand-authored
        # Word field syntax, including actual referenced endnote relationship.
        md=root/'fixture.md';md.write_text('Body before LIT_BODY body after.[^one]\n\nSecond body.[^two]\n\nUnchanged body.[^three]\n\nLIT_BIB\n\n[^one]: LIT_NOTE_FIRST\n[^two]: LIT_NOTE_SECOND\n[^three]: Unchanged note content.\n')
        generated=root/'generated.docx';tagged=root/'tagged.docx';src=root/'legacy.docx';subprocess.run([pandoc,str(md),'-o',str(generated)],check=True,timeout=60);instrument_docx(generated,tagged)
        parts={'word/document.xml':{'lit:bibliography':BIB},'word/footnotes.xml':{'lit:cite:first':FOOT},'word/endnotes.xml':{'lit:cite:second':END}}
        with zipfile.ZipFile(tagged) as z:
            changes={}
            for path,fields in parts.items():
                doc=parse_xml(z.read(path))
                for sdt in descendants(doc,W,'sdt'):
                    tag=descendants(sdt,W,'tag')[0].getAttributeNS(W,'val')
                    if tag not in fields:continue
                    fragment=parse_xml(f'<w:p xmlns:w="{W}">{fields[tag]}</w:p>'.encode());p=sdt.parentNode
                    for node in list(fragment.documentElement.childNodes):p.insertBefore(doc.importNode(node,True),sdt)
                    p.removeChild(sdt)
                if path=='word/document.xml':
                    # Pandoc may combine body text in one run; retain an
                    # ordinary prefix/suffix around the inserted field.
                    t=next(t for t in descendants(doc,W,'t') if 'LIT_BODY' in t.firstChild.data);run=t.parentNode;p=run.parentNode;before,after=t.firstChild.data.split('LIT_BODY');t.firstChild.data=before
                    fragment=parse_xml(f'<w:p xmlns:w="{W}">{BODY}<w:r><w:t>{escape(after)}</w:t></w:r></w:p>'.encode());ref=run.nextSibling
                    for node in list(fragment.documentElement.childNodes):p.insertBefore(doc.importNode(node,True),ref)
                changes[path]=doc.toxml(encoding='utf-8')
        clone_zip(tagged,src,changes);sourcehash=digest(src)
        resolver=lambda req:call_cli(exe,lib,['resolve-zotero-citation-uris',str(db)],req)
        renderer=lambda req:call_cli(exe,lib,['csl-render'],req)
        plan,_,_=inspect(src,'apa',resolver);assert not plan['issues'];req=plan['request'];assert len(req['clusters'])==3;assert [c['note_number'] for c in req['clusters']]==[None,1,2]
        units={u['title']:u['unit_id'] for c in plan['citations'] for u in c['units']};assert len(units)==2 and units['Personal Fixture']!=units['Group Fixture'];assert req['clusters'][0]['items'][0]['unit_id']==units['Personal Fixture'];assert req['clusters'][0]['items'][1]['unit_id']==units['Group Fixture']
        original_manifest=json.loads(cli(lib,'show',units['Personal Fixture']));assert original_manifest['attachments'][0]['sha256']==pdfhash and len(original_manifest['annotations'])==1
        output=root/'converted.docx';review=root/'review.json';script=Path(__file__).with_name('migrate_zotero_docx.py');base=['--cli',exe,'--library',str(lib),'--zotero-source',str(db),'--style','apa']
        subprocess.run([sys.executable,str(script),'preview',str(src),str(review),*base],check=True,capture_output=True,timeout=180);assert json.loads(review.read_text())==plan
        bad=subprocess.run([sys.executable,str(script),'convert',str(src),str(review),*base,'--output',str(output),'--confirm-sha256','0'*64],capture_output=True,timeout=180);assert bad.returncode and not output.exists()
        subprocess.run([sys.executable,str(script),'convert',str(src),str(review),*base,'--output',str(output),'--confirm-sha256',digest(review)],check=True,capture_output=True,timeout=180);assert output.is_file()
        saved=root/'writer-saved';saved.mkdir();subprocess.run([soffice,'--headless',f'-env:UserInstallation={(root/"save-profile").as_uri()}','--convert-to','docx','--outdir',str(saved),str(output)],check=True,timeout=90,capture_output=True);reopened=saved/output.name;assert reopened.is_file()
        restore=root/'restored';cli(restore,'init')
        for uid in units.values():
            pack=root/(uid+'.lit');cli(lib,'export',uid,pack);cli(restore,'import',pack);cli(restore,'verify',uid)
        restored=lambda req:call_cli(exe,restore,['resolve-zotero-citation-uris',str(db)],req)
        assert inspect(src,'apa',restored)[0]==plan
        recovered_manifest=json.loads(cli(restore,'show',units['Personal Fixture']));assert recovered_manifest['attachments']==original_manifest['attachments'] and recovered_manifest['annotations']==original_manifest['annotations']
        updated=copy.deepcopy(req);updated['document_revision']=2;updated['clusters'][0]['items'][0]['locator']='77';updated['style']='ieee';rendered=call_cli(exe,restore,['csl-render'],updated);refreshed=root/'refreshed.docx';apply(reopened,refreshed,rendered,updated['document_id'],2,True)
        for doc in (output,refreshed):
            dest=root/(doc.stem+'-pdf');dest.mkdir();subprocess.run([soffice,'--headless',f'-env:UserInstallation={(root/(doc.stem+"-profile")).as_uri()}','--convert-to','pdf','--outdir',str(dest),str(doc)],check=True,timeout=90,capture_output=True)
            with fitz.open(dest/(doc.stem+'.pdf')) as rendered_pdf:txt=' '.join(p.get_text() for p in rendered_pdf)
            assert 'Body before' in txt and 'body after' in txt and 'Unchanged note content.' in txt,txt
            assert ('77' if doc==refreshed else '42') in txt,txt
        assert digest(src)==sourcehash and digest(db)==dbhash and digest(pdf)==pdfhash
        print(json.dumps({'native_cli_sha256':digest(exe),'actual_imported_units':2,'exact_scope_duplicate_keys':True,'actual_native_clusters':3,'actual_lit_restores':2,'actual_review_confirm_cli':True,'actual_writer_save_reopen_refresh':True,'actual_writer_pdf_refresh':True,'source_docx_db_pdf_unchanged':True,'separate_annotations_recovered':True}))
if __name__=='__main__':
    p=argparse.ArgumentParser();p.add_argument('--cli');p.add_argument('--pandoc',default='pandoc');p.add_argument('--soffice',default='soffice');a=p.parse_args()
    if a.cli:native_run(str(Path(a.cli).resolve(strict=True)),a.pandoc,a.soffice)
    else:unittest.main(argv=[__file__])
