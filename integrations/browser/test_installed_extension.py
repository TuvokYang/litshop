#!/usr/bin/env python3
"""Actual headed Chromium extension action / activeTab integration smoke test.

Runs an unpacked *production* extension in a fresh sandboxed Chromium profile.
The operator invokes the actual toolbar extension action and clicks Save page;
this script never navigates directly to the popup or sends capture POSTs. Native
CLI read-back verifies the result. A normal desktop or authenticated X display
with full Chromium is required. No user account or existing profile is used.
"""
from pathlib import Path
import argparse,base64,functools,http.server,json,os,secrets,socket,subprocess,tempfile,threading,time
from playwright.sync_api import sync_playwright

def free_port():
    with socket.socket() as s:s.bind(('127.0.0.1',0));return s.getsockname()[1]

def run(executable,chromium,timeout):
    exe=str(Path(executable).resolve());chrome=str(Path(chromium).resolve())
    extension=Path(__file__).resolve().parent
    with tempfile.TemporaryDirectory(prefix='lit-extension-action-') as tmp:
        root=Path(tmp);site=root/'site';site.mkdir();library=root/'library';requests=[]
        (site/'article.html').write_text('''<!doctype html><html><head><title>Local toolbar fixture</title><meta name="citation_title" content="Installed extension evidence"><meta name="citation_doi" content="https://doi.org/10.1234/TOOLBAR"><meta name="citation_author" content="Fixture Author"><link rel="stylesheet" href="style.css"></head><body><p id="selection">Toolbar selected evidence.</p><img src="image.png" alt="fixture"></body></html>''',encoding='utf-8')
        (site/'style.css').write_text('body{font:20px sans-serif;background:#fff}',encoding='utf-8')
        (site/'image.png').write_bytes(base64.b64decode('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMBAAZ+3icAAAAASUVORK5CYII='))
        class FixtureHandler(http.server.SimpleHTTPRequestHandler):
            def do_GET(self):
                requests.append(self.path);return super().do_GET()
        server=http.server.ThreadingHTTPServer(('127.0.0.1',0),functools.partial(FixtureHandler,directory=str(site)))
        threading.Thread(target=server.serve_forever,daemon=True).start()
        port=free_port();token=secrets.token_urlsafe(32)
        subprocess.run([exe,'--library',str(library),'init'],check=True,capture_output=True)
        env={**os.environ,'LIT_CONNECTOR_TOKEN':token}
        connector=subprocess.Popen([exe,'--library',str(library),'connector','--port',str(port)],env=env,stdout=subprocess.PIPE,stderr=subprocess.PIPE)
        try:
            with sync_playwright() as p:
                context=p.chromium.launch_persistent_context(str(root/'profile'),headless=False,executable_path=chrome,chromium_sandbox=True,ignore_default_args=['--disable-extensions'],args=['--disable-extensions-except='+str(extension),'--load-extension='+str(extension),'--no-first-run','--no-default-browser-check','--disable-background-networking','--disable-sync','--disable-component-update'])
                try:
                    # Guard against accidental external navigation in this
                    # fixture. The local extension and native endpoints remain.
                    context.route('http://**/*',lambda route:route.continue_() if route.request.url.startswith('http://127.0.0.1:') else route.abort())
                    context.route('https://**/*',lambda route:route.abort())
                    page=context.pages[0] if context.pages else context.new_page()
                    page.goto(f'http://127.0.0.1:{server.server_port}/article.html')
                    page.evaluate("()=>{const r=document.createRange();r.selectNodeContents(document.querySelector('#selection'));const s=getSelection();s.removeAllRanges();s.addRange(r)}")
                    page.bring_to_front()
                    print('In the opened test Chromium window, click Extensions (puzzle icon) then litshop Connector. Do not navigate directly to popup.html.',flush=True)
                    print(f'Enter temporary connector port {port}, token {token}, leave offline snapshot checked, then click Save page.',flush=True)
                    print('The temporary profile and token are discarded after this test.',flush=True)
                    until=time.monotonic()+timeout;unit=None
                    while time.monotonic()<until:
                        if connector.poll() is not None:raise RuntimeError('Native connector exited')
                        try:
                            result=subprocess.check_output([exe,'--library',str(library),'list'],text=True,stderr=subprocess.DEVNULL,timeout=3)
                            rows=[line for line in result.splitlines() if '\t' in line]
                            if rows:
                                if len(rows)!=1:raise RuntimeError('Expected one captured unit')
                                unit=rows[0].split('\t',1)[0];break
                        except (subprocess.CalledProcessError,subprocess.TimeoutExpired):pass
                        page.wait_for_timeout(300)
                    if not unit:raise TimeoutError('No actual toolbar capture received; this test did not pass')
                finally:
                    context.close()
            connector.terminate();connector.wait(timeout=5)
            m=json.loads(subprocess.check_output([exe,'--library',str(library),'show',unit],text=True))
            assert m['title']=='Installed extension evidence'
            assert m['metadata']['doi']=='10.1234/toolbar'
            assert m['notes'][0]['text']=='Toolbar selected evidence.'
            assert len(m['attachments'][0]['resources'])>=3
            assert not any(path.startswith('/resources/') for path in requests)
            print('Actual installed Chromium extension toolbar action/activeTab capture + authenticated native CLI read-back passed')
        finally:
            if connector.poll() is None:
                connector.terminate()
                try:connector.wait(timeout=5)
                except subprocess.TimeoutExpired:connector.kill();connector.wait()
            server.shutdown();server.server_close()

if __name__=='__main__':
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('executable');parser.add_argument('--chromium',required=True,help='Full headed Chromium executable, not headless shell')
    parser.add_argument('--timeout',type=int,default=120,help='Seconds for manual toolbar click')
    a=parser.parse_args();run(a.executable,a.chromium,a.timeout)
