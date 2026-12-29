#!/usr/bin/env python3
"""Real Chromium DOM regression using fully intercepted HTTPS synthetic pages.
No external connection, installed toolbar, or real publisher access."""
import argparse
from pathlib import Path
from urllib.parse import urlsplit
from playwright.sync_api import sync_playwright, Error

def main(chromium, unsandboxed):
    source=(Path(__file__).parent/'popup.js').read_text()
    extract=source[source.index('function collectVisibleBrowserPage('):source.index('let browserPreview=')]
    fixtures={
      '/article': '''<title>Fixture science</title><main><p>Visible evidence.</p>
        <span hidden>HIDDEN_SECRET</span><p style="display:none">DISPLAY_SECRET</p>
        <p style="opacity:0">OPACITY_SECRET</p><p style="opacity:.001">FAINT_SECRET</p>
        <p style="color:transparent">TRANSPARENT_SECRET</p>
        <p style="position:absolute;left:-9999px">OFFSCREEN_SECRET</p>
        <p style="visibility:hidden">VISIBILITY_SECRET</p>
        <div style="position:absolute;left:200px;top:150px">COVERED_SECRET</div>
        <div style="position:absolute;left:190px;top:140px;width:250px;height:40px;background:white"></div>
        <form><input value="INPUT_SECRET"><textarea>TEXTAREA_SECRET</textarea><p>FORM_SECRET</p></form>
        <div contenteditable>EDIT_SECRET</div><div aria-hidden="true">ARIA_SECRET</div>
        <iframe srcdoc="<p>FRAME_SECRET</p>"></iframe>
        <div style="margin-top:2000px">BELOW_SECRET</div></main>''',
      '/navigation': '''<title>Fixture links</title><main><p>Visible science</p><a href="/papers/two">Paper two</a><a href="https://other.org/paper">Other</a><a href="/papers/three?token=secret">Query</a><a href="/papers/three#section">Fragment</a><a href="/log-out">Action</a><a hidden href="/papers/hidden">Hidden</a><a href="/papers/covered" style="position:absolute;left:-2000px">Offscreen</a><form><a href="/papers/form">Form link</a></form></main>''',
      '/login':'<title>Fixture</title><p>Visible account</p>',
      '/password':'<title>Fixture Science</title><input type=password value=FAKESECRET><p>Visible evidence</p>',
      '/captcha-page':'<title>Fixture</title><p>Robot verification</p>',
      '/challenge-shaped':'<title>Fixture</title><p>Visible evidence</p><div data-sitekey="fake"></div>',
      '/modal':'<title>Fixture</title><p>Visible evidence</p><dialog open>Private dialog</dialog>',
      '/hidden':'<title>Fixture</title><p hidden>Hidden only</p>',
      '/credential':'<title>Fixture</title><p>Authorization: Bearer FAKESECRET</p>',
      '/ambiguous':'<title>Fixture</title><p>Hidden\u202e format</p>',
      '/changed':'<title>Fixture changed</title><p>Different evidence</p>',
    }
    base='https://example.org'
    with sync_playwright() as p:
        browser=p.chromium.launch(executable_path=chromium,headless=True,chromium_sandbox=not unsandboxed)
        try:
            page=browser.new_page(viewport={'width':1000,'height':720})
            # Every request is fulfilled or aborted, including the negative
            # localhost/private origin cases; this test has no network side effect.
            def serve(route):
                path=urlsplit(route.request.url).path
                body=fixtures.get(path,fixtures['/article'])
                route.fulfill(status=200,content_type='text/html; charset=utf-8',body=body)
            page.route('**/*',serve)
            for path in ['/article','/article?keyword=paper#section2']:
                page.goto(base+path)
                captured=page.evaluate(f'({extract})',page.url)
                assert captured['origin']==base and captured['title']=='Fixture science'
                assert captured['text']=='Visible evidence.',captured
            page.goto(base+'/navigation')
            nav=page.evaluate(f'([url,nav])=>({extract})(url,nav)',[page.url,True])
            assert nav['navigation']['links']==[{'label':'Paper two','url':base+'/papers/two'}],nav
            page.goto(base+'/navigation?query=paper')
            try: page.evaluate(f'([url,nav])=>({extract})(url,nav)',[page.url,True])
            except Error: pass
            else: raise AssertionError('query navigation capability accepted')
            for url in [base+path for path in ['/login','/password','/captcha-page','/challenge-shaped','/modal','/hidden',
                   '/credential','/ambiguous','/lo%67in','/article?access%5Ftoken=FAKESECRET','/article#access_token=FAKESECRET',
                   '/article#/oauth/return']]+['http://example.org/article','https://127.0.0.1/article',
                   'https://intranet/article','https://docs.private.internal/article','https://example.org:8443/article']:
                page.goto(url)
                try: page.evaluate(f'({extract})',page.url)
                except Error: pass
                else: raise AssertionError('unexpected disclosure: '+url.split('?')[0])
            page.goto(base+'/changed')
            try: page.evaluate(f'({extract})',base+'/article')
            except Error: pass
            else: raise AssertionError('stale URL accepted')
        finally: browser.close()
    print('PASS intercepted HTTPS Chromium DOM, credential/origin/occlusion and challenge refusals, stale URL; no installed toolbar claim.')

if __name__=='__main__':
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--chromium',default='/usr/bin/chromium')
    parser.add_argument('--allow-local-fixture-unsandboxed',action='store_true')
    args=parser.parse_args();main(args.chromium,args.allow_local_fixture_unsandboxed)
