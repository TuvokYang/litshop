#!/usr/bin/env python3
"""Exercise the production Writer edit macro against the real native Rust CSL
connector, with a controlled document/dialog host double, not a Writer process.

Run: python test_cluster_native.py /path/to/litshop
No existing user library or document, credential, coauthoring, or Office runtime.
"""
import copy
import json
import os
from pathlib import Path
import secrets
import subprocess
import sys
import tempfile
from unittest.mock import patch

import litshop_citations as adapter
from test_lit_citations import TestWriterTransaction
from test_live_uno import cli, port, wait_connector


def run(exe):
    with tempfile.TemporaryDirectory(prefix='lit-writer-cluster-') as temp:
        root=Path(temp);library=root/'library'
        cli(exe,library,'init')
        for title,family,year in [('Alpha evidence','Doe',2024),('Beta evidence','Smith',2025),('Gamma evidence','Jones',2026)]:
            record={'api_version':1,'title':title,'metadata':{'title':title,'type':'book','author':[{'family':family,'given':'Jane'}],'issued':{'date-parts':[[year]]},'publisher':'Synthetic Press'}}
            source=root/'record.json';source.write_text(json.dumps(record),encoding='utf-8')
            cli(exe,library,'capture-json',str(source))
        p=port();token=secrets.token_urlsafe(32);base=f'http://127.0.0.1:{p}'
        env={**os.environ,'LIT_CITATION_URL':base,'LIT_CITATION_TOKEN':token}
        process=subprocess.Popen([exe,'--library',str(library),'citation-connector','--port',str(p)],env=env,stdout=subprocess.DEVNULL,stderr=subprocess.PIPE)
        try:
            wait_connector(base,token)
            with patch.dict(os.environ,{'LIT_CITATION_URL':base,'LIT_CITATION_TOKEN':token,'http_proxy':'http://127.0.0.1:1','no_proxy':''}):
                status=adapter.call('status');assert status['citation_backend']['engine']=='native'
                hits={x['title']:x['id'] for x in adapter.call('items?q=evidence')['items']}
                assert len(hits)==3,hits
                a,b,c=[hits[x+' evidence'] for x in ('Alpha','Beta','Gamma')]
                fixture=TestWriterTransaction();fixture.setUp()
                before={'document_id':'native-cluster-proof','revision':2,'style':'ieee','locale':None,'clusters':{'a':{'id':'a','items':[{'unit_id':a},{'unit_id':b}],'note_number':7},'b':{'id':'b','items':[{'unit_id':a}]}}}
                fixture.before=before;fixture.props.raw=json.dumps(before,indent=2)
                calls=[]
                original_call=adapter.call
                def actual(path,data=None):
                    result=original_call(path,data)
                    if path=='render':calls.append((copy.deepcopy(data),copy.deepcopy(result)))
                    return result
                # Add Gamma after Alpha, move Gamma to the front, edit Beta
                # locator, remove Alpha from this cluster, affixes, Apply.
                picks=[(0,1),(0,),(1,4),(0,),(2,0),(1,3),(0,5),(0,6)]
                inputs=['Gamma','8','page','normal','See ','!']
                with patch.object(adapter,'document',return_value=fixture.doc),patch.object(adapter,'ordered',return_value=fixture.names),patch.object(adapter,'selected_bookmark',return_value='lit:cite:a'),patch.object(adapter,'dialog_context',return_value='bound'),patch.object(adapter,'check_dialog_context'),patch.object(adapter,'_choose_lists',side_effect=picks),patch.object(adapter,'input_dialog',side_effect=inputs),patch.object(adapter,'call',side_effect=actual),patch.object(adapter,'replace_bookmark',side_effect=fixture.replace),patch.object(adapter,'notify') as notify:
                    adapter.edit_citation()
                    notify.assert_called_once_with('Updated 2 citations and bibliography')
                assert len(calls)==1,calls
                request,result=calls[0];state=adapter.state(fixture.doc)
                expected={'id':'a','items':[{'unit_id':c},{'unit_id':b,'locator':'8','label':'page'}],'note_number':7,'prefix':'See ','suffix':'!'}
                assert state['clusters']['a']==expected,state
                assert state['clusters']['b']==before['clusters']['b']
                assert state['revision']==3 and state['document_id']==before['document_id']
                assert request['clusters']==[expected,before['clusters']['b']]
                assert set(result['unit_revisions'])=={a,b,c}
                assert result['clusters'][0]['text']['plain'].startswith('See ')
                assert result['clusters'][0]['text']['plain'].endswith('!')
                assert '8' in result['clusters'][0]['text']['plain']
                assert fixture.anchors['lit:cite:a'].String==result['clusters'][0]['text']['plain']
                assert fixture.anchors['lit:cite:b'].String==result['clusters'][1]['text']['plain']
                assert fixture.anchors[adapter.BIB].String=='\n'.join(x['text']['plain'] for x in result['bibliography'])
                assert fixture.doc.Text.String.startswith('User text ')
                assert token not in fixture.props.raw
                print('Native CSL Writer cluster dispatch PASS; 1 render, revision 2→3, exact ordered stable IDs, locator/affixes, unrelated cluster preserved, bibliography refreshed')
                print('Actual native rendered text:',result['clusters'][0]['text']['plain'],result['clusters'][1]['text']['plain'])
        finally:
            process.terminate()
            try:process.wait(timeout=5)
            except subprocess.TimeoutExpired:process.kill();process.wait()
            if process.stderr:process.stderr.close()


if __name__=='__main__':
    run(str(Path(sys.argv[1]).resolve(strict=True)))
