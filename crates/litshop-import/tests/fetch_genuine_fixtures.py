#!/usr/bin/env python3
"""Fetch pinned official Zotero public test data blobs, not application code.

Explicit network operation. Writes only to the requested fixture directory.
No fixture is included in the Lit source archive; no third-party code runs.
"""
import argparse,base64,hashlib,json,pathlib,urllib.request,zipfile,io
BLOBS={
    'zotero-4.0.sqlite.zip':('d35425d7273fb0114f19ed50328737bf3f1504a5','bdf1e1de626d807283d88fe3cb65d4a1e84b7f05bae187c5ab5744776e19dfcf'),
    'book_and_child_note.ris':('90d6c12ca5006bc61a2c6908badbd341bb6f531e','2b795322deaaaac7059768ad53271285d17f9f8d09ed22ab731a08198c5a7c33'),
    'mods.xml':('f2329c19210d0d4ba8332076121a1839ae950cdd','b98048e46f22877f15cabe6f0011c22244dffefaf17b8cdd699bdccd9019e71e'),
    'zotero_rdf.xml':('49e1a427155053f781e666e2b1a560664512962c','60b9b3699af8dccfe7a198485092dc23c9dd5e372689b8c6240dce5283207dec'),
    'citavi-test-project.ctv6':('f5c3ce630eb60037de207c4a151382cb49621c33','e03d60e936a4dcd6db031180aa22e9fc1195e988f299d66b45471941192b61fb'),
}
def sha(data):return hashlib.sha256(data).hexdigest()
def obtain(directory):
    directory.mkdir(parents=True,exist_ok=True)
    for name,(blob,expected) in BLOBS.items():
        path=directory/name
        if path.exists():
            data=path.read_bytes()
            if sha(data)!=expected:raise ValueError('Existing fixture hash mismatch: '+name)
        else:
            request=urllib.request.Request('https://api.github.com/repos/zotero/zotero/git/blobs/'+blob,headers={'User-Agent':'litshop-genuine-fixtures','Accept':'application/vnd.github+json'})
            with urllib.request.urlopen(request,timeout=30) as response: body=response.read(8*1024*1024)
            result=json.loads(body)
            if result.get('sha')!=blob:raise ValueError('GitHub blob identity mismatch')
            data=base64.b64decode(result['content'])
            if sha(data)!=expected:raise ValueError('Fixture hash mismatch: '+name)
            with path.open('xb') as stream:stream.write(data)
        print(name,expected)
        if name.endswith('.zip'):
            with zipfile.ZipFile(io.BytesIO(data)) as archive:
                if archive.namelist()!=['zotero.sqlite']:raise ValueError('Unexpected fixture ZIP entries')
                info=archive.getinfo('zotero.sqlite')
                if info.file_size>4*1024*1024:raise ValueError('Fixture expanded size limit')
                raw=archive.read(info)
            if sha(raw)!='f2908c0101bdb3c370fe89d05442a02f760d9812dc2de0c495d9bb7d737936c2':raise ValueError('Database fixture hash mismatch')
            dest=directory/'zotero-4.0.sqlite'
            if dest.exists():
                if dest.read_bytes()!=raw:raise ValueError('Existing extracted DB mismatch')
            else:
                with dest.open('xb') as stream:stream.write(raw)
if __name__=='__main__':
    p=argparse.ArgumentParser(description=__doc__);p.add_argument('directory',type=pathlib.Path);obtain(p.parse_args().directory)
