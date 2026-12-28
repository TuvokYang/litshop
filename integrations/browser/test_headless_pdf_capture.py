#!/usr/bin/env python3
"""Actual sandboxed Chromium DOM PDF collector + native connector + .lit restore.
Only self-authored local HTTP fixture; direct viewer helper uses a tab API double
and actual Chromium same-origin fetch, not actual installed extension toolbar.
"""
import argparse,base64,hashlib,http.server,json,os,pathlib,secrets,subprocess,tempfile,threading,time,uuid
from urllib.parse import urlsplit
from test_headless_capture import free_port,local_request
from urllib.error import HTTPError

PNG=base64.b64decode('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMBAAZ+3icAAAAASUVORK5CYII=')
def sha(data):return hashlib.sha256(data).hexdigest()
def run(exe,chromium,owner_fixture=None):
    import fitz
    from playwright.sync_api import sync_playwright
    exe=pathlib.Path(exe).resolve(strict=True);binary=pathlib.Path(chromium).resolve(strict=True);exe_sha=sha(exe.read_bytes())
    with tempfile.TemporaryDirectory(prefix='lit-browser-pdf-') as d:
        root=pathlib.Path(d);pdf=root/'original.pdf';lib=root/'library';restored=root/'restored'
        with fitz.open() as authored:
            authored.new_page().insert_text((72,72),'Self-authored full text capture fixture');authored.save(pdf)
        original=pdf.read_bytes();pdf_sha=sha(original);requests=[];outside=[]
        class Handler(http.server.BaseHTTPRequestHandler):
            def log_message(self,*args):pass
            def do_GET(self):
                path=urlsplit(self.path).path;requests.append(path)
                def send(status,mime,data,headers=()):
                    self.send_response(status);self.send_header('Content-Type',mime);self.send_header('Content-Length',str(len(data)))
                    for k,v in headers:self.send_header(k,v)
                    self.end_headers();self.wfile.write(data)
                if path.startswith('/page-'):
                    dest={'/page-good':'/full.pdf?access_token=DO_NOT_PERSIST','/page-denied':'/denied.pdf','/page-foreign':'https://outside.invalid/foreign.pdf','/page-redirect':'/redirect.pdf','/page-fake':'/fake.pdf','/page-missing':'','/page-alternate':''}.get(path,'')
                    tag=f'<meta name="citation_pdf_url" content="{dest}">' if dest else '<link rel="alternate" type="application/pdf" href="/full.pdf">' if path=='/page-alternate' else ''
                    html=f'<!doctype html><html><head><title>Synthetic article</title><meta name="citation_title" content="Independent full text fixture"><meta name="citation_doi" content="10.1234/PDF-CAPTURE"><meta name="citation_author" content="Doe, Jane">{tag}<link rel="stylesheet" href="/style.css"></head><body><p id="evidence">Selected evidence text.</p><img src="/figure.png"></body></html>'
                    send(200,'text/html',html.encode(),[('Set-Cookie','fixture_session=ordinary; SameSite=Lax; Path=/')]);return
                if path=='/full.pdf':
                    # Ordinary authorized browser session cookie, no paywall or
                    # custom Authorization/Referer/token synthesis by collector.
                    if 'fixture_session=ordinary' not in self.headers.get('Cookie',''):send(403,'text/plain',b'cookie required');return
                    send(200,'application/pdf',original);return
                if path=='/denied.pdf':send(403,'application/pdf',b'access denied');return
                if path=='/fake.pdf':send(200,'text/html',b'<html>not PDF</html>');return
                if path=='/redirect.pdf':send(302,'text/plain',b'', [('Location','/full.pdf')]);return
                if path=='/style.css':send(200,'text/css',b'p{color:rgb(12,34,56)}');return
                if path=='/figure.png':send(200,'image/png',PNG);return
                send(404,'text/plain',b'not found')
        srv=http.server.ThreadingHTTPServer(('127.0.0.1',0),Handler);t=threading.Thread(target=srv.serve_forever,daemon=True);t.start();origin=f'http://127.0.0.1:{srv.server_port}'
        def cli(l,*args):
            r=subprocess.run([str(exe),'--library',str(l),*map(str,args)],capture_output=True,text=True,timeout=90);assert not r.returncode,r.stderr;return r.stdout
        cli(lib,'init');port=free_port();token=secrets.token_urlsafe(32);callback=f'http://127.0.0.1:{port}';proc=subprocess.Popen(([str(pathlib.Path(owner_fixture).resolve(strict=True)),'--library',str(lib),'--port',str(port)] if owner_fixture else [str(exe),'--library',str(lib),'connector','--port',str(port)]),env={**os.environ,'LIT_CONNECTOR_TOKEN':token},stdout=subprocess.DEVNULL,stderr=subprocess.PIPE)
        source=(pathlib.Path(__file__).parent/'popup.js').read_text();collector=source[source.index('async function collectPage('):source.index("byId('check').addEventListener")].strip();direct=source[source.index('async function directPdfTab('):source.index('// Runs only after')].strip()
        records=[];saved_payload=None
        try:
            for _ in range(100):
                try:info=local_request(callback,token,'status');break
                except Exception:time.sleep(.05)
            else:raise RuntimeError('Native connector unavailable')
            assert info['pdf_capture'] is True and info['max_pdf_bytes']==48*1024*1024
            scope=info['capture_scope']
            def submit(data):
                data.pop('warnings',None);data.update(operation_id=str(uuid.uuid4()),expected_capture_scope=scope);response=local_request(callback,token,'capture',data);return response['unit_id']
            with sync_playwright() as p:
                browser=p.chromium.launch(headless=True,executable_path=str(binary),chromium_sandbox=True)
                try:
                    page=browser.new_page();page.route('**/*',lambda r:r.continue_() if r.request.url.startswith(origin+'/') else (outside.append(urlsplit(r.request.url).hostname),r.abort()))
                    for name,want,available in [('good',True,True),('alternate',True,True),('good',False,False),('denied',True,False),('foreign',True,False),('redirect',True,False),('fake',True,False),('missing',True,False)]:
                        url=origin+'/page-'+name;page.goto(url,wait_until='networkidle');page.evaluate("()=>{const r=document.createRange();r.selectNodeContents(document.querySelector('#evidence'));getSelection().removeAllRanges();getSelection().addRange(r);}")
                        before=requests.count('/full.pdf');data=page.evaluate(f'args=>({collector})(...args)',[True,url,want]);assert data['selection']=='Selected evidence text.' and data['metadata']['DOI']=='10.1234/PDF-CAPTURE'
                        if available:
                            assert data['pdf']['sha256']==pdf_sha and base64.b64decode(data['pdf']['data_base64'])==original and requests.count('/full.pdf')==before+1
                        else:
                            assert 'pdf' not in data and requests.count('/full.pdf')==before,(name,requests)
                            if want:assert 'pdf_unavailable' in data['warnings']
                        uid=submit(data);records.append((uid,available,True));
                        if name=='good' and want:saved_payload=dict(data);assert local_request(callback,token,'capture',saved_payload)['unit_id']==uid
                    # Actual normal browser fetch using production direct helper.
                    # Fake tab API reflects a direct viewer whose scripting is
                    # unavailable; no assertion of real installed extension UI.
                    tab={'id':17,'url':origin+'/full.pdf?access_token=DO_NOT_PERSIST','title':'Fixture PDF'}
                    direct_data=page.evaluate(f'async tab=>{{const api={{tabs:{{get:async id=>tab}}}};return await ({direct})(tab);}}',tab)
                    assert direct_data['pdf']['sha256']==pdf_sha and 'DO_NOT_PERSIST' not in json.dumps({k:v for k,v in direct_data.items() if k!='pdf'});records.append((submit(direct_data),True,False))
                finally:browser.close()
            assert outside==[],outside
            broken=dict(saved_payload,operation_id=str(uuid.uuid4()),pdf={**saved_payload['pdf'],'sha256':'f'*64})
            try:local_request(callback,token,'capture',broken)
            except HTTPError as e:assert e.code==422
            else:raise AssertionError('Wrong hash admitted')
            changed=dict(saved_payload,pdf={**saved_payload['pdf'],'sha256':'f'*64})
            try:local_request(callback,token,'capture',changed)
            except HTTPError as e:assert e.code==422
            else:raise AssertionError('Changed committed operation admitted')
        finally:
            proc.terminate()
            try:proc.wait(timeout=5)
            except subprocess.TimeoutExpired:proc.kill();proc.wait()
            srv.shutdown();srv.server_close();t.join(timeout=5)
        assert len(cli(lib,'list').strip().splitlines())==len(records) # no partial unit after invalid PDF
        for uid,fulltext,snapshot in records:
            cli(lib,'verify',uid);m=json.loads(cli(lib,'show',uid));assert len(m['attachments'])==int(fulltext)+int(snapshot)
            if snapshot:assert m['metadata']['doi']=='10.1234/pdf-capture' and m['notes'][0]['text']=='Selected evidence text.'
            assert 'DO_NOT_PERSIST' not in json.dumps(m)
            a=next((a for a in m['attachments'] if a['media_type']=='application/pdf'),None)
            if fulltext:assert a and a['file_name']=='fulltext.pdf' and a['sha256']==pdf_sha and (lib/'units'/uid/a['relative_path']).read_bytes()==original
            else:assert a is None
            pack=root/(uid+'.lit');cli(lib,'export',uid,pack);cli(restored,'import',pack);cli(restored,'verify',uid);other=json.loads(cli(restored,'show',uid));assert other['attachments']==m['attachments'] and other['metadata']==m['metadata'] and other['notes']==m['notes']
            if fulltext:
                restored_pdf=restored/'units'/uid/a['relative_path'];assert restored_pdf.read_bytes()==original
                with fitz.open(restored_pdf) as r:assert 'Self-authored full text capture fixture' in r[0].get_text()
        assert pdf.read_bytes()==original and sha(exe.read_bytes())==exe_sha
        print(json.dumps({'cli_sha256':exe_sha,'chromium_sha256':sha(binary.read_bytes()),'sandbox_enabled':True,'desktop_owner_fixture':bool(owner_fixture),'capture_service_sha256':sha(pathlib.Path(owner_fixture).read_bytes()) if owner_fixture else exe_sha,'actual_capture_units':len(records),'actual_pdf_attachments':sum(x[1] for x in records),'independent_lit_restores':len(records),'same_origin_session_access':True,'cross_origin_redirect_denied':True,'pdf_opt_out_and_unavailable_metadata_saved':True,'pdf_hash_replay_and_atomic_failure':True,'original_pdf_unchanged':True,'source_site_stopped_before_restore':True,'external_requests':len(outside),'direct_pdf_helper_tab_api_double':True,'installed_toolbar_tested':False},indent=2))
if __name__=='__main__':
    p=argparse.ArgumentParser(description=__doc__);p.add_argument('executable');p.add_argument('--chromium',required=True);p.add_argument('--owner-fixture',help='Actual bounded owner connector example executable instead of standalone CLI connector');a=p.parse_args();run(a.executable,a.chromium,a.owner_fixture)
