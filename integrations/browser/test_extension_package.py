#!/usr/bin/env python3
"""Validate genuine source ZIP structure, locale coverage, permissions, icons.
Does not install the browser extension or claim an actual toolbar runtime.
"""
from pathlib import Path
import hashlib,json,re,struct,subprocess,sys,tempfile,zipfile
ROOT=Path(__file__).resolve().parent
with tempfile.TemporaryDirectory() as d:
    root=Path(d);a=root/'first';b=root/'second'
    for target in (a,b):subprocess.run([sys.executable,str(ROOT/'build_extension.py'),str(target)],check=True,capture_output=True)
    hashes={}
    for name in ('chromium','firefox'):
        filename=f'lit-connector-{name}.zip';raw=(a/filename).read_bytes();assert raw==(b/filename).read_bytes();hashes[name]=hashlib.sha256(raw).hexdigest()
        with zipfile.ZipFile(a/filename) as z:
            assert z.testzip() is None and len(z.namelist())==len(set(z.namelist()));m=json.loads(z.read('manifest.json'))
            assert m['version']=='0.6.5' and m['default_locale']=='en' and m['permissions']==['activeTab','scripting','storage'] and m['host_permissions']==['http://127.0.0.1/*']
            assert name=='firefox' if 'browser_specific_settings' in m else name=='chromium'
            en=json.loads(z.read('_locales/en/messages.json'));zh=json.loads(z.read('_locales/zh_CN/messages.json'));assert set(en)==set(zh)
            for key in re.findall(r'__MSG_([A-Za-z0-9_]+)__',json.dumps(m)):assert key in en
            for key in re.findall(r'data-i18n(?:-placeholder)?="([A-Za-z0-9_]+)"',z.read('popup.html').decode()):assert key in en
            for key in ('saveButton','checkButton','forgetButton','recoverButton','discardButton','browserNavCheck','browserNavOpen','browserNavDeny'):assert len(zh[key]['message'])==2 and len(en[key]['message'].split())==1
            for n,path in m['icons'].items():
                png=z.read(path);assert png[:8]==b'\x89PNG\r\n\x1a\n' and struct.unpack('>II',png[16:24])==(int(n),int(n))
                assert m['action']['default_icon'][n]==path
            assert 'icons/lit-unit.svg' in z.namelist() and b'download' not in json.dumps(m['permissions']).encode()
    print(json.dumps({'deterministic_source_zips':True,'locale_keys_exact':True,'compact_button_labels':True,'only_active_tab_and_loopback_host_permissions':True,'composite_icon_png_sizes':[16,32,48,128],'sha256':hashes,'installed_toolbar_tested':False},indent=2))
