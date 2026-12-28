#!/usr/bin/env python3
"""Actual unpacked Chromium extension action + selected article PDF integration.

Only a disposable synthetic local site/library/profile; browser sandbox stays on.
The real extension action is opened with its declared _execute_action keyboard
shortcut. Uses X11 input for the action and popup controls if manually requested, or the actually opened popup target, never directly
navigates to popup.html, never emulates extension APIs or sends a capture POST.
Requires a full headed Chromium, a dedicated authenticated X11 test display and
xdotool. No existing profile or account. Optional screenshots of synthetic UI.
"""
import argparse, hashlib, http.server, json, os, secrets, subprocess, tempfile, threading, time
from pathlib import Path
from urllib.parse import urlsplit
from playwright.sync_api import sync_playwright
from test_installed_extension import free_port

def pdf(label):
    data=b'%PDF-1.4\n'; offsets=[]
    stream=f'BT /F1 12 Tf 20 50 Td ({label}) Tj ET'.encode()
    objects=[b'<< /Type /Catalog /Pages 2 0 R >>',b'<< /Type /Pages /Kids [3 0 R] /Count 1 >>', b'<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>',b'<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>',f'<< /Length {len(stream)} >>\nstream\n'.encode()+stream+b'\nendstream']
    for i, obj in enumerate(objects,1):
        offsets.append(len(data));data+=f'{i} 0 obj\n'.encode()+obj+b'\nendobj\n'
    xref=len(data);data+=b'xref\n0 6\n0000000000 65535 f \n'+b''.join(f'{x:010d} 00000 n \n'.encode() for x in offsets)+f'trailer\n<< /Size 6 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n'.encode()
    return data

def run(args):
    exe=str(Path(args.executable).resolve(strict=True));chrome=str(Path(args.chromium).resolve(strict=True));extension=Path(__file__).resolve().parent
    with tempfile.TemporaryDirectory(prefix='lit-installed-selected-pdf-') as td:
        root=Path(td);lib=root/'library';out=root/'independent.lit';restored=root/'restored';traffic=[];original=pdf('Beta owned PDF')
        class Handler(http.server.BaseHTTPRequestHandler):
            def log_message(self,*a):pass
            def do_GET(self):
                path=urlsplit(self.path).path; traffic.append((path,self.headers.get('Cookie'),self.headers.get('Referer')))
                if path=='/results':
                    records=[{'@type':'ScholarlyArticle','headline':name,'doi':f'10.1234/{name.lower()}','url':f'http://127.0.0.1:{self.server.server_port}/{name.lower()}','author':[{'name':name+' Author'}],'encoding':{'@type':'MediaObject','encodingFormat':'application/pdf','contentUrl':f'/{name.lower()}.pdf'}} for name in ['Alpha','Beta']]
                    body=('<html><head><title>Local results</title><script type="application/ld+json">'+json.dumps({'@type':'ItemList','itemListElement':[{'item':x} for x in records]})+'</script></head><body>Owned Alpha and Beta listing</body></html>').encode(); mime='text/html'
                elif path=='/beta.pdf':body=original;mime='application/pdf'
                elif path=='/alpha.pdf':body=pdf('Alpha must not be requested');mime='application/pdf'
                else:self.send_error(404);return
                self.send_response(200);self.send_header('Content-Type',mime);self.send_header('Content-Length',str(len(body)))
                if path=='/results':self.send_header('Set-Cookie','fixture_cookie=private; SameSite=Lax; Path=/')
                self.end_headers();self.wfile.write(body)
        srv=http.server.ThreadingHTTPServer(('127.0.0.1',0),Handler);threading.Thread(target=srv.serve_forever,daemon=True).start()
        port=free_port();token=secrets.token_urlsafe(32)
        def cli(l,*a):return subprocess.check_output([exe,'--library',str(l),*map(str,a)],text=True,timeout=90)
        cli(lib,'init');proc=subprocess.Popen([exe,'--library',str(lib),'connector','--port',str(port)],env={**os.environ,'LIT_CONNECTOR_TOKEN':token},stdout=subprocess.DEVNULL,stderr=subprocess.PIPE)
        def x(*a):subprocess.run([args.xdotool,*a],check=True,stdout=subprocess.DEVNULL,timeout=10);time.sleep(.12)
        try:
            with sync_playwright() as p:
                ctx=p.chromium.launch_persistent_context(str(root/'profile'),headless=False,executable_path=chrome,chromium_sandbox=True,ignore_default_args=['--disable-extensions'],args=['--disable-extensions-except='+str(extension),'--load-extension='+str(extension),'--no-first-run','--no-default-browser-check','--disable-background-networking','--disable-sync','--disable-component-update','--window-size=1100,850','--window-position=0,0'])
                try:
                    ctx.route('http://**/*',lambda r:r.continue_() if r.request.url.startswith('http://127.0.0.1:') else r.abort())
                    ctx.route('https://**/*',lambda r:r.abort())
                    page=ctx.pages[0] if ctx.pages else ctx.new_page();page.goto(f'http://127.0.0.1:{srv.server_port}/results');page.bring_to_front();page.wait_for_timeout(1000)
                    # Native browser shortcut, not script navigation.
                    x('key','alt+shift+l');time.sleep(1)
                    print('Actual extension shortcut invoked',flush=True)
                    if args.manual:
                        print(f'In real popup enter port {port}, token {token}; Save, select Beta, check Include selected PDF, Save again.',flush=True)
                    else:
                        # Popup opens with first input focused or no focused control
                        # depending on Chromium. A native CDP popup page may be
                        # discoverable, but we never create one by direct navigation.
                        pop=next((q for q in ctx.pages if q.url.startswith('chrome-extension://') and q.url.endswith('/popup.html')),None)
                        if pop is not None:
                            pop.locator('#port').fill(str(port));pop.locator('#token').fill(token);pop.locator('#save').click();pop.locator('#article_picker').wait_for(state='visible')
                            assert not pop.locator('#article_pdf').is_checked();assert (pop.locator('#article_select option').nth(2).text_content() or '').startswith('Beta');pop.locator('#article_select').select_option('1');pop.locator('#article_pdf').check();pop.locator('#save').click()
                        else:
                            raise RuntimeError('Actual popup target is not exposed by Playwright. Rerun with --manual and operate the real popup.')
                    deadline=time.monotonic()+args.timeout;uid=None
                    while time.monotonic()<deadline:
                        if proc.poll() is not None:raise RuntimeError('connector exited')
                        rows=[l for l in cli(lib,'list').splitlines() if '\t' in l]
                        if rows:
                            assert len(rows)==1;uid=rows[0].split('\t')[0];break
                        page.wait_for_timeout(300)
                    if args.screenshot:
                        subprocess.run(['import','-window','root',args.screenshot],check=True)
                    if not uid:raise TimeoutError('No actual selected PDF captured through real extension popup')
                finally:ctx.close()
            proc.terminate();proc.wait(timeout=5)
            m=json.loads(cli(lib,'show',uid));assert m['title']=='Beta' and m['metadata']['doi']=='10.1234/beta' and m['notes']==[]
            assert len(m['attachments'])==1;att=m['attachments'][0];assert att['sha256']==hashlib.sha256(original).hexdigest()
            assert (lib/'units'/uid/att['relative_path']).read_bytes()==original
            cli(lib,'export',uid,out);cli(restored,'import',out);cli(restored,'verify',uid)
            assert (restored/'units'/uid/att['relative_path']).read_bytes()==original
            assert [x for x in traffic if x[0].endswith('.pdf')]==[('/beta.pdf',None,None)],traffic
            print(json.dumps({'actual_installed_action':True,'artifact_sha256':att['sha256'],'native_sha256':hashlib.sha256(Path(exe).read_bytes()).hexdigest(),'exact_pdf_requests':['/beta.pdf'],'cookie_omitted':True,'referrer_omitted':True,'independent_restore':True},indent=2))
        finally:
            if proc.poll() is None:proc.terminate();proc.wait(timeout=5)
            srv.shutdown();srv.server_close()

if __name__=='__main__':
    p=argparse.ArgumentParser(description=__doc__);p.add_argument('executable');p.add_argument('--chromium',required=True);p.add_argument('--xdotool',required=True);p.add_argument('--timeout',type=int,default=30);p.add_argument('--manual',action='store_true');p.add_argument('--screenshot');run(p.parse_args())
