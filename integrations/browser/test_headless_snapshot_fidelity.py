#!/usr/bin/env python3
"""Real sandboxed Chromium CSSOM/date capture -> native CLI -> source-only restore.

Only test-authored loopback fixtures, no browser account/toolbar claim or
external web pages. The same production collectPage function runs inside the
actual DOM. An independently restored .lit snapshot is served read-only from
a separate loopback origin after the original site has stopped.
"""
import argparse
import base64
import functools
import hashlib
import http.server
import json
import os
import pathlib
import secrets
import shutil
import subprocess
import tempfile
import threading
import time
import uuid
from urllib.parse import urlsplit
from test_headless_capture import free_port, local_request

PNG=base64.b64decode('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMBAAZ+3icAAAAASUVORK5CYII=')
DATES=[
    ('2024/2/29','2024-02-29',{'date-parts':[[2024,2,29]]}),
    ('2022-11/2023-02-03','2022-11/2023-02-03',{'date-parts':[[2022,11],[2023,2,3]]}),
    ('2022~','2022~',{'date-parts':[[2022]],'circa':True}),
    ('2022?','2022?',{'literal':'2022?'}),
    ('2024-02-31','2024-02-31',{'literal':'2024-02-31'}),
    ('2024-02-29T15:09:08+08:00','2024-02-29',{'date-parts':[[2024,2,29]]}),
]

def sha(path):return hashlib.sha256(pathlib.Path(path).read_bytes()).hexdigest()
def server_for(path,requests):
    class Handler(http.server.SimpleHTTPRequestHandler):
        def do_GET(self):requests.append(self.path.split('?',1)[0]);return super().do_GET()
        def log_message(self,*args):pass
    srv=http.server.ThreadingHTTPServer(('127.0.0.1',0),functools.partial(Handler,directory=str(path)))
    t=threading.Thread(target=srv.serve_forever,daemon=True);t.start();return srv,t

def stop(srv,t):srv.shutdown();srv.server_close();t.join(timeout=5)

def run(exe,chromium):
    from playwright.sync_api import sync_playwright
    exe=pathlib.Path(exe).resolve(strict=True);binary=pathlib.Path(chromium).resolve(strict=True);before=sha(exe)
    with tempfile.TemporaryDirectory(prefix='lit-browser-snapshot-fidelity-') as d:
        root=pathlib.Path(d);site=root/'site';site.mkdir();(site/'nested').mkdir();library=root/'library';restored=root/'restored';
        for i,(raw,date,issued) in enumerate(DATES):
            (site/f'article-{i}.html').write_text(f'''<!doctype html><html><head><title>Independent date capture {i}</title><meta name="citation_title" content="Independent date capture {i}"><meta name="citation_publication_date" content="{raw}"><meta name="dc.date" content="1999"><meta name="citation_author" content="Doe, Jane"><link rel="stylesheet" href="style.css"><style>.fixture {{color: rgb(12,34,56); background-image:url("inline image.png");}}</style></head><body><article><p id="selection" class="fixture">Selected evidence.</p><img src="figure space.png" alt="fixture"></article></body></html>''',encoding='utf-8')
        (site/'style.css').write_text('@import "nested/import.css" screen; .fixture { background-image: url("figure space.png"); margin-left: 11px; }',encoding='utf-8')
        (site/'nested'/'import.css').write_text('.fixture {font-size: 23px; border: 2px solid rgb(1, 2, 3); background-image:url("../figure space.png");}',encoding='utf-8')
        for name in ('figure space.png','inline image.png'):(site/name).write_bytes(PNG)
        original_hashes={str(p.relative_to(site)):sha(p) for p in site.rglob('*') if p.is_file()}
        reqs=[];server,thread=server_for(site,reqs);origin=f'http://127.0.0.1:{server.server_port}'
        def cli(lib,*args):
            result=subprocess.run([str(exe),'--library',str(lib),*map(str,args)],text=True,capture_output=True,timeout=60)
            assert result.returncode==0,result.stderr;return result.stdout
        cli(library,'init');port=free_port();token=secrets.token_urlsafe(32);env={**os.environ,'LIT_CONNECTOR_TOKEN':token};proc=subprocess.Popen([str(exe),'--library',str(library),'connector','--port',str(port)],env=env,stdout=subprocess.PIPE,stderr=subprocess.PIPE)
        records=[];browser_sha=sha(binary);blocked=[];live_style=None
        source=(pathlib.Path(__file__).parent/'popup.js').read_text('utf-8');start=source.index('async function collectPage(');end=source.index("byId('check').addEventListener",start);collector=source[start:end].strip()
        try:
            callback=f'http://127.0.0.1:{port}'
            for _ in range(80):
                try:scope=local_request(callback,token,'status')['capture_scope'];break
                except Exception:time.sleep(.1)
            else:raise RuntimeError('native connector did not start')
            with sync_playwright() as p:
                b=p.chromium.launch(headless=True,executable_path=str(binary),chromium_sandbox=True)
                try:
                    page=b.new_page()
                    def route(r):
                        if r.request.url.startswith(origin+'/'):r.continue_()
                        else:blocked.append(urlsplit(r.request.url).scheme);r.abort()
                    page.route('**/*',route)
                    for i,(raw,date,issued) in enumerate(DATES):
                        page.goto(f'{origin}/article-{i}.html',wait_until='networkidle')
                        # Actual rendered styles from imported, external and
                        # inline sheets; not inferred from fixture strings.
                        style=page.locator('#selection').evaluate("e=>{const s=getComputedStyle(e);return {color:s.color,fontSize:s.fontSize,marginLeft:s.marginLeft,borderTopWidth:s.borderTopWidth}}")
                        assert style=={'color':'rgb(12, 34, 56)','fontSize':'23px','marginLeft':'11px','borderTopWidth':'2px'},style
                        if i==0:
                            live_style=style
                            # Actual DOM navigation identity guard. No capture
                            # request is submitted for either rejected page.
                            url=f'{origin}/article-{i}.html'
                            try:page.evaluate(f'(args)=>({collector})(...args)',[False,url+'/wrong'])
                            except Exception as e:assert 'navigated before capture' in str(e),e
                            else:raise AssertionError('stale click URL was admitted')
                            page.evaluate("()=>{window.fixtureFetch=window.fetch;window.fetch=(...a)=>{history.replaceState(null,'','#changed-during-collection');return window.fixtureFetch(...a);};}")
                            try:page.evaluate(f'(args)=>({collector})(...args)',[True,url])
                            except Exception as e:assert 'navigated during capture' in str(e),e
                            else:raise AssertionError('navigation during capture was admitted')
                            finally:page.evaluate("()=>{window.fetch=window.fixtureFetch;history.replaceState(null,'',location.pathname);}")
                        for offline in (False,True):
                            if offline:page.evaluate("()=>{const r=document.createRange();r.selectNodeContents(document.querySelector('#selection'));const s=getSelection();s.removeAllRanges();s.addRange(r);}")
                            else:page.evaluate('()=>getSelection().removeAllRanges()')
                            if offline and i==0:
                                # Change the real DOM selection from the first
                                # asynchronous resource fetch, not a mocked
                                # collector result. The original selection
                                # must survive in the native note.
                                page.evaluate("()=>{window.fixtureFetch=window.fetch;window.fetch=(...a)=>{getSelection().removeAllRanges();return window.fixtureFetch(...a);};}")
                                try:payload=page.evaluate(f'(args)=>({collector})(...args)',[offline,page.url]);assert page.evaluate('()=>getSelection().toString()')==''
                                finally:page.evaluate('()=>{window.fetch=window.fixtureFetch;}')
                            else:payload=page.evaluate(f'(args)=>({collector})(...args)',[offline,page.url])
                            assert payload['metadata']['date']==raw and 'issued' not in payload['metadata'],payload['metadata']
                            if offline:
                                css=[r for r in payload['resources'] if r['mime']=='text/css'];assert len(css)==3,[(r['path'],r['mime']) for r in payload['resources']]
                                text='\n'.join(base64.b64decode(r['data_base64']).decode() for r in css);assert '@import url("' in text and 'font-size: 23px' in text and 'color: rgb(12, 34, 56)' in text,text
                                assert payload['selection']=='Selected evidence.'
                            else:assert payload['html'] is None and payload['resources']==[]
                            payload.pop('warnings',None);payload['operation_id']=str(uuid.uuid4());payload['expected_capture_scope']=scope
                            result=local_request(callback,token,'capture',payload);records.append((result['unit_id'],offline,raw,date,issued))
                finally:b.close()
            assert not any(p.startswith('/resources/') for p in reqs),reqs
            # Direct hostile authenticated input proves the native CSS boundary
            # independently from browser serialization; no malicious URL sent.
            payload={'api_version':1,'title':'Native CSS boundary fixture','html':'<html><head><link rel="stylesheet" href="resources/style.css"></head><body>Fixture</body></html>','resources':[],'metadata':{},'operation_id':str(uuid.uuid4()),'expected_capture_scope':scope}
            def add(path,mime,data):payload['resources'].append({'path':path,'mime':mime,'data_base64':base64.b64encode(data).decode()})
            add('resources/style.css','text/css',b'''@import "https://outside.invalid/secret?token=OMITME";@import "inner.css";a{background:url("figure space.png")}.b{background:u\\72l(https://outside.invalid/secret);background-image:image-set("https://outside.invalid/secret" 1x,url("missing.png") 2x)}''')
            add('resources/inner.css','text/css',b'a{color:blue}');add('resources/figure space.png','image/png',PNG)
            hostile=local_request(callback,token,'capture',payload)['unit_id']
        finally:
            proc.terminate()
            try:proc.wait(timeout=5)
            except subprocess.TimeoutExpired:proc.kill();proc.wait()
            stop(server,thread)
        assert not blocked,blocked
        assert all(sha(site/name)==digest for name,digest in original_hashes.items())
        first_offline=None
        for uid,offline,raw,date,issued in records:
            cli(library,'verify',uid);m=json.loads(cli(library,'show',uid));assert m['metadata']['date']==date,(raw,m['metadata']['date'])
            csl=json.loads(cli(library,'export-bibliography','--format','csl-json',uid))[0];assert csl['issued']==issued,(raw,csl['issued'])
            assert json.loads(m['metadata']['extra']['csl_json'])['date']==raw
            if offline:
                assert m['notes'][0]['text']=='Selected evidence.';assert len(m['attachments'])==1
                if first_offline is None:first_offline=(uid,m['attachments'][0])
            else:assert not m['attachments']
            pack=root/f'{uid}.lit';cli(library,'export',uid,pack);cli(restored,'import',pack);cli(restored,'verify',uid);other=json.loads(cli(restored,'show',uid));assert other['metadata']==m['metadata'] and other['attachments']==m['attachments'] and other['notes']==m['notes']
        cli(library,'verify',hostile);m=json.loads(cli(library,'show',hostile));assert int(m['metadata']['extra']['snapshot_css_omissions'])>=4
        a=m['attachments'][0];res=next(r for r in a['resources'] if r['relative_path'].endswith('/style.css'));cssfile=library/'units'/hostile/res['relative_path'];assert sha(cssfile)==res['sha256'];css=cssfile.read_text();assert 'outside.invalid' not in css and 'OMITME' not in css and 'missing.png' not in css and 'inner.css' in css and 'figure space.png' in css,css
        uid,attachment=first_offline;unitroot=restored/'units'/uid;entry=unitroot/attachment['relative_path'];assert sha(entry)==attachment['sha256'];view=root/'view';view.mkdir();
        # Copy only exact verified snapshot entry/resources into a disposable
        # static server. Never serve the user's whole native library.
        for f in [attachment,*attachment['resources']]:
            src=unitroot/f['relative_path'];assert sha(src)==f['sha256'];relative=src.relative_to(entry.parent);dest=view/relative;dest.parent.mkdir(parents=True,exist_ok=True);shutil.copyfile(src,dest)
        saved_requests=[];saved_server,saved_thread=server_for(view,saved_requests);saved_origin=f'http://127.0.0.1:{saved_server.server_port}'
        try:
            with sync_playwright() as p:
                b=p.chromium.launch(headless=True,executable_path=str(binary),chromium_sandbox=True)
                try:
                    page=b.new_page();page.route('**/*',lambda r:r.continue_() if r.request.url.startswith(saved_origin+'/') else (blocked.append(urlsplit(r.request.url).scheme),r.abort()))
                    page.goto(saved_origin+'/'+entry.name,wait_until='networkidle');actual=page.locator('#selection').evaluate("e=>{const s=getComputedStyle(e);return {color:s.color,fontSize:s.fontSize,marginLeft:s.marginLeft,borderTopWidth:s.borderTopWidth}}")
                    assert actual==live_style,(actual,live_style)
                    assert page.locator('img').evaluate('e=>e.complete && e.naturalWidth>0')
                finally:b.close()
        finally:stop(saved_server,saved_thread)
        assert not blocked,blocked;assert sha(exe)==before
        print(json.dumps({'cli_sha256':before,'actual_chromium_sha256':browser_sha,'sandbox_enabled':True,'actual_date_cases':len(DATES),'actual_capture_units':len(records),'independent_restores':len(records),'direct_hostile_css_sanitized':True,'actual_restored_snapshot_render':True,'actual_style_exact':live_style,'source_site_stopped_before_restored_render':True,'original_fixture_files_unchanged':True,'external_browser_requests':len(blocked),'selection_survives_async_asset_capture':True,'stale_click_and_mid_capture_navigation_rejected':True,'installed_toolbar_tested':False},indent=2))

if __name__=='__main__':
    p=argparse.ArgumentParser(description=__doc__);p.add_argument('executable');p.add_argument('--chromium',required=True);a=p.parse_args();run(a.executable,a.chromium)
