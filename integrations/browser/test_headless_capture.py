#!/usr/bin/env python3
"""Actual Chromium DOM + production browser collector + native connector CLI.
Does not claim extension toolbar/activeTab installation testing. A trusted local
fixture is served over loopback, the real popup collectPage function runs in a
headless Chromium page, and its JSON is sent to the same authenticated native
connector used by the extension. No user browsing/account or third-party pages.
"""
from pathlib import Path
import argparse,base64,functools,http.server,json,os,secrets,socket,subprocess,tempfile,threading,time,urllib.request

def free_port():
    with socket.socket() as s:s.bind(('127.0.0.1',0));return s.getsockname()[1]
def local_request(base,token,endpoint,body=None):
    req=urllib.request.Request(base+'/v1/'+endpoint,headers={'Authorization':'Bearer '+token,'Content-Type':'application/json','Origin':'chrome-extension://abcdefghijklmnopqrstuvwxyzabcdef'},data=None if body is None else json.dumps(body).encode())
    with urllib.request.urlopen(req,timeout=30) as r:return json.load(r)
def run(exe,browser_executable=None,allow_local_fixture_unsandboxed=False):
    from playwright.sync_api import sync_playwright
    with tempfile.TemporaryDirectory() as tmp:
        tmp=Path(tmp);site=tmp/'site';site.mkdir();library=tmp/'library';(site/'article.html').write_text('''<!doctype html><html><head><title>Real browser fixture</title><meta name="citation_title" content="A Browser Evidence Fixture"><meta name="citation_doi" content="https://doi.org/10.1234/BROWSER"><meta name="citation_author" content="Doe, Jane"><meta name="citation_author" content="Research Group"><script type="application/ld+json">{"@graph":[{"@type":"WebPage","name":"Generic page"},{"@type":"ScholarlyArticle","headline":"A Browser Evidence Fixture","author":[{"@type":"Person","givenName":"Jane","familyName":"Doe"},{"@type":"Organization","name":"Research Group"}],"identifier":{"@type":"PropertyValue","propertyID":"DOI","value":"10.1234/BROWSER"},"isPartOf":{"@type":"Periodical","name":"Synthetic Journal"},"datePublished":"2026-02-28"}]}</script><link rel="stylesheet" href="style.css"></head><body><article><p id="selection">Selected evidence.</p><img src="image.png" alt="fixture"></article></body></html>''',encoding='utf-8');(site/'style.css').write_text('body{background:#fff} .fixture{background-image:url(image.png)}',encoding='utf-8');(site/'image.png').write_bytes(base64.b64decode('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMBAAZ+3icAAAAASUVORK5CYII='))
        requests=[]
        class FixtureHandler(http.server.SimpleHTTPRequestHandler):
            def do_GET(self):
                requests.append(self.path)
                return super().do_GET()
            def log_message(self,format,*args):
                # Do not log credential-bearing query strings, even in fixture.
                print("Fixture GET",self.path.split('?',1)[0],flush=True)
        server=http.server.ThreadingHTTPServer(('127.0.0.1',0),functools.partial(FixtureHandler,directory=str(site)));thread=threading.Thread(target=server.serve_forever,daemon=True);thread.start();base_url=f'http://127.0.0.1:{server.server_port}/article.html?id=42&access_token=LOCAL_FIXTURE_SECRET'
        subprocess.run([exe,'--library',str(library),'init'],check=True,capture_output=True);port=free_port();token=secrets.token_urlsafe(32);env={**os.environ,'LIT_CONNECTOR_TOKEN':token};proc=subprocess.Popen([exe,'--library',str(library),'connector','--port',str(port)],env=env,stdout=subprocess.PIPE,stderr=subprocess.PIPE)
        try:
            callback=f'http://127.0.0.1:{port}'
            for _ in range(80):
                try:local_request(callback,token,'status');break
                except Exception:time.sleep(.1)
            else:raise RuntimeError('native connector did not start')
            with sync_playwright() as p:
                path=browser_executable or p.chromium.executable_path
                if not Path(path).is_file():raise FileNotFoundError(f'Chromium binary unavailable: {path}')
                browser=p.chromium.launch(headless=True,executable_path=path,chromium_sandbox=not allow_local_fixture_unsandboxed)
                try:
                    page=browser.new_page();page.goto(base_url,wait_until='networkidle');page.evaluate("()=>{const r=document.createRange();r.selectNodeContents(document.querySelector('#selection'));const s=getSelection();s.removeAllRanges();s.addRange(r);}")
                    source=(Path(__file__).parent/'popup.js').read_text('utf-8');start=source.index('async function collectPage(');end=source.index("byId('check').addEventListener",start)
                    collector=source[start:end].strip();request=page.evaluate(f'({collector})',True)
                finally:browser.close()
            assert request['title']=='A Browser Evidence Fixture';assert request['selection']=='Selected evidence.';assert request['metadata']['DOI']=='10.1234/BROWSER';assert request['metadata']['author']==[{'family':'Doe','given':'Jane'},{'literal':'Research Group'}];assert request['metadata']['type']=='article-journal';assert request['metadata']['container-title']=='Synthetic Journal';assert 'LOCAL_FIXTURE_SECRET' not in request['url'];assert request['url'].endswith('id=42');assert any(r['mime']=='image/png' for r in request['resources']);assert any(r['mime']=='text/css' for r in request['resources'])
            assert not any(path.startswith('/resources/') for path in requests), 'Rewritten snapshot paths unexpectedly triggered live-page requests'
            request.pop('warnings',None);reply=local_request(callback,token,'capture',request);unit=reply['unit_id']
        finally:
            proc.terminate()
            try:proc.wait(timeout=5)
            except subprocess.TimeoutExpired:proc.kill();proc.wait()
            server.shutdown();server.server_close()
        result=subprocess.check_output([exe,'--library',str(library),'show',unit],text=True);manifest=json.loads(result);assert manifest['metadata']['doi']=='10.1234/browser';assert manifest['metadata']['creators']==['Jane Doe','Research Group'];assert manifest['metadata']['publication']=='Synthetic Journal';assert manifest['metadata']['url'].endswith('id=42');assert 'LOCAL_FIXTURE_SECRET' not in json.dumps(manifest);assert manifest['notes'][0]['text']=='Selected evidence.';assert len(manifest['attachments'][0]['resources'])>=3
        print('Actual Chromium DOM collector + authenticated native CLI capture passed; extension toolbar installation not tested.')
if __name__=='__main__':
    arg=argparse.ArgumentParser(description=__doc__);arg.add_argument('executable');arg.add_argument('--chromium');arg.add_argument('--allow-local-fixture-unsandboxed',action='store_true',help='Only for self-created loopback fixture when OS sandbox unavailable');a=arg.parse_args();run(a.executable,a.chromium,a.allow_local_fixture_unsandboxed)
