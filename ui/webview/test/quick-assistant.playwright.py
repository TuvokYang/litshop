"""Actual Playwright mouse/keyboard regression for the shared assistant.
The test owns a synthetic, explicitly scoped host port. No provider, real
material, or user library is accessed. Browser-launch failure is a failure.
"""
import json
import os
import subprocess
import time
import urllib.request
from pathlib import Path
from playwright.sync_api import sync_playwright

root = Path(__file__).resolve().parent.parent
port = int(os.environ.get("PLAYWRIGHT_TEST_PORT", "4191"))
base = f"http://127.0.0.1:{port}"
server = subprocess.Popen(["node", "serve.mjs"], cwd=root,
                          env={**os.environ, "PORT": str(port), "HOST": "127.0.0.1", "LITSHOP_LEGACY_COMPONENT_TEST": "1"},
                          stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
try:
    for _ in range(100):
        try:
            with urllib.request.urlopen(base + "/index.html", timeout=0.2):
                break
        except OSError:
            time.sleep(0.1)
    else:
        raise RuntimeError("Litshop WebView server did not become ready")
    with sync_playwright() as playwright:
        launch = {"headless": True}
        if os.environ.get("CHROMIUM"):
            launch["executable_path"] = os.environ["CHROMIUM"]
        browser = playwright.chromium.launch(**launch)
        try:
            page = browser.new_page(viewport={"width": 360, "height": 580})
            page.goto(base + "/index.html")
            page.evaluate("""async () => {
              const {QuickAssistantView}=await import('./legacy-test/quick-assistant-view.js');
              const stylesheet=document.createElement('link');
              stylesheet.rel='stylesheet';stylesheet.href='./quick-assistant.css';document.head.append(stylesheet);
              const mount=document.createElement('main');
              mount.style.cssText='width:100%;height:100%;min-width:0';document.body.replaceChildren(mount);
              window.outgoing=[];
              window.assistant=new QuickAssistantView(mount,{binding:'assistant-test-binding-01',dispatch:i=>outgoing.push(i)});
              window.applySnapshot=(revision,phase,canSend)=>assistant.applyHostSnapshot({
                version:1,type:'quickAssistant.snapshot',binding:'assistant-test-binding-01',
                thread:'assistant-test-thread-01',revision,phase,canSend,canStop:false,
                canNew:canSend,canReference:canSend,canAttach:canSend,messages:[]
              });
              if(!applySnapshot(1,'opening',false))throw Error('opening snapshot rejected');
            }""")
            draft = page.get_by_role("textbox", name="输入消息")
            draft.click()
            draft.press_sequentially("A usable draft")
            assert draft.input_value() == "A usable draft"
            assert page.get_by_role("button", name="发送").is_disabled()
            page.evaluate("applySnapshot(2,'ready',true)")
            assert draft.input_value() == "A usable draft"
            assert draft.evaluate("(e)=>e===document.activeElement")
            for width in (360, 280, 200):
                page.set_viewport_size({"width": width, "height": 580})
                box = page.locator(".qa-input-box").bounding_box()
                send = page.get_by_role("button", name="发送").bounding_box()
                assert box and send and box["x"] <= send["x"] and send["x"]+send["width"] <= box["x"]+box["width"]+1
                assert box["y"] <= send["y"] and send["y"]+send["height"] <= box["y"]+box["height"]+1
                assert page.locator(".quick-assistant").evaluate("(e)=>e.scrollWidth<=e.clientWidth+1")
            page.get_by_role("button", name="发送").click()
            assert page.evaluate("outgoing.map(i=>[i.operation,i.text,i.revision])") == [["send", "A usable draft", 2]]
            print("Playwright: input, focus, narrow 3 widths, send passed")

            # Actual shared LibraryView DOM, with its explicitly labelled
            # fixture host. This checks click/layout, not native PDF display.
            page.set_viewport_size({"width": 900, "height": 600})
            page.goto(base + "/library-preview.html")
            rows = page.get_by_role("option")
            rows.first.wait_for()
            assert rows.count() == 3
            b = rows.nth(1)
            b.click()
            assert b.get_attribute("aria-selected") == "true"
            selected = page.locator(".shared-library-inspector").inner_text()
            for _ in range(3):
                b.click()
                assert b.get_attribute("aria-selected") == "true"
                assert page.locator(".shared-library-inspector").inner_text() == selected
                assert rows.count() == 3
            for i in (2, 0, 1, 0):
                rows.nth(i).click()
                assert rows.nth(i).get_attribute("aria-selected") == "true"
                assert page.locator(".shared-library-rows").is_visible()
            for width in (480, 320, 240):
                page.set_viewport_size({"width": width, "height": 600})
                assert page.locator(".shared-library-inspector dl").evaluate("""(dl)=>{
                  const cells=[...dl.querySelectorAll('dd')].map(x=>x.getBoundingClientRect());
                  return cells.every((r,i)=>i===0||r.top>=cells[i-1].bottom-1)
                    &&dl.scrollWidth<=dl.clientWidth+1;
                }""")
            print("Playwright: repeated literature item selection and narrow metadata rows passed")
        finally:
            browser.close()
finally:
    server.terminate()
    try:
        server.wait(timeout=5)
    except subprocess.TimeoutExpired:
        server.kill()
        server.wait()
