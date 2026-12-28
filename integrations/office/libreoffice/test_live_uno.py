#!/usr/bin/env python3
"""Actual LibreOffice Writer UNO bookmark lifecycle smoke test.

Requires LibreOffice's matching Python UNO package (e.g. python3-uno on
Linux); run with a Python interpreter that supports import uno. Uses only an
isolated temporary profile and a fresh local document, plus the real Lit
citation connector process. No remote account or existing document is used.
"""
import argparse, hashlib, json, os, pathlib, secrets, socket, subprocess, tempfile, time, urllib.request
import litshop_citations as adapter

def port():
    with socket.socket() as s:s.bind(('127.0.0.1',0));return s.getsockname()[1]
def cli(exe, root, *args):
    return subprocess.check_output([exe,'--library',str(root),*args],text=True)
def wait_connector(base,token):
    for _ in range(100):
        try:
            r=urllib.request.Request(base+'/v1/items?q=Independent',headers={'Authorization':'Bearer '+token})
            with urllib.request.urlopen(r,timeout=.5) as response:return json.load(response)
        except Exception:time.sleep(.1)
    raise RuntimeError('Native citation connector failed to start')
def fixture_render(path,request):
    assert path=='render'
    plain='(Doe, 2024, p. 42)' if request['style']=='apa' else '[1, p. 42]'
    return {'api_version':1,'document_id':request['document_id'],'document_revision':request['document_revision'],'clusters':[{'id':c['id'],'text':{'plain':plain}} for c in request['clusters']],'bibliography':[{'text':{'plain':'Independent evidence. Journal of Synthetic Evidence','html':'Independent evidence. <i>Journal of Synthetic Evidence</i>' if request['style']=='apa' else 'Independent evidence. Journal of Synthetic Evidence'}},{'text':{'plain':'Second entry'}}]}

def assert_journal_style(doc,italic):
    import uno
    anchor=doc.getBookmarks().getByName(adapter.BIB).getAnchor()
    string=anchor.String;phrase='Journal of Synthetic Evidence'
    at=string.index(phrase);cursor=doc.Text.createTextCursorByRange(anchor.getStart())
    assert cursor.goRight(len(string[:at].encode('utf-16-le'))//2,False) if at else True
    assert cursor.goRight(len(phrase),True)
    assert cursor.String==phrase
    expected=uno.Enum('com.sun.star.awt.FontSlant','ITALIC' if italic else 'NONE')
    assert cursor.CharPosture==expected,repr(cursor.CharPosture)

def run(exe,soffice,fixture_citations=False,separate_runtime=False,pandoc=None):
    if pandoc and fixture_citations:raise ValueError('Pandoc requires actual native connector, not fixture responses')
    if pandoc:pandoc=str(pathlib.Path(pandoc).resolve(strict=True))
    expected_apa='(Doe, 2022–2023, p. 42)' if pandoc else '(Doe, 2024, p. 42)'
    import uno
    from com.sun.star.beans import PropertyValue
    def prop(k,v):
        p=PropertyValue();p.Name=k;p.Value=v;return p
    with tempfile.TemporaryDirectory(prefix='lit-uno-test-') as temp:
        root=pathlib.Path(temp);lib=root/'library';citation_port=port();uno_port=port()
        token=secrets.token_urlsafe(32);base=f'http://127.0.0.1:{citation_port}'
        env={**os.environ,'LIT_CITATION_TOKEN':token,'LIT_CITATION_URL':base}
        # A separately installed UNO Python client may connect via the
        # remote wire protocol without injecting its libraries into Writer.
        child_env=dict(env)
        if separate_runtime:
            for key in ('LD_LIBRARY_PATH','PYTHONPATH','URE_BOOTSTRAP'):
                child_env.pop(key,None)
        (root/'run').mkdir()
        child_env.update({'HOME':str(root),'XDG_CONFIG_HOME':str(root/'config'),'XDG_CACHE_HOME':str(root/'cache'),'XDG_RUNTIME_DIR':str(root/'run'),'GSETTINGS_BACKEND':'memory','SAL_USE_VCLPLUGIN':'svp'})
        cp=None
        original_call=adapter.call
        if fixture_citations:
            adapter.call=fixture_render
        else:
            if not exe:raise ValueError('Provide compiled native Lit CLI or explicitly use --fixture-citations')
            cli(exe,lib,'init')
            inp=root/'fixture.json';inp.write_text(json.dumps({'api_version':1,'title':'Independent evidence','metadata':{'title':'Independent evidence','type':'article-journal','author':[{'family':'Doe','given':'Jane'}],'issued':{'date-parts':[[2022,11],[2023,2,3]] if pandoc else [[2024]]},'container-title':'Journal of Synthetic Evidence','volume':'12','issue':'3','page':'10-20'}}),encoding='utf-8')
            cli(exe,lib,'capture-json',str(inp))
            inp.write_text(json.dumps({'api_version':1,'title':'Secondary reference','metadata':{'title':'Secondary reference','type':'book','author':[{'family':'Smith','given':'John'}],'issued':{'date-parts':[[2025]]},'publisher':'Synthetic Press'}}),encoding='utf-8');cli(exe,lib,'capture-json',str(inp))
            cmd=[exe,'--library',str(lib),'citation-connector','--port',str(citation_port)]
            if pandoc:cmd+=['--pandoc',pandoc]
            cp=subprocess.Popen(cmd,env=env,stdout=subprocess.DEVNULL,stderr=subprocess.PIPE)
        lp=subprocess.Popen([soffice,'--headless','--invisible','--nologo','--nodefault','--norestore',f'-env:UserInstallation={(root/"profile").as_uri()}',f'--accept=socket,host=127.0.0.1,port={uno_port};urp;StarOffice.ComponentContext'],env=child_env,stdout=subprocess.DEVNULL,stderr=subprocess.PIPE)
        old={k:os.environ.get(k)for k in ('LIT_CITATION_TOKEN','LIT_CITATION_URL')}
        doc=None
        try:
            os.environ.update({'LIT_CITATION_TOKEN':token,'LIT_CITATION_URL':base})
            if fixture_citations:unit='fixture-unit'
            else:
                items=wait_connector(base,token)['items'];assert len(items)==1;unit=items[0]['id']
                status_req=urllib.request.Request(base+'/v1/status',headers={'Authorization':'Bearer '+token})
                with urllib.request.urlopen(status_req,timeout=3) as response:
                    status=json.load(response)
                if pandoc:
                    assert status['citation_backend']['engine']=='pandoc'
                    assert status['citation_backend']['date_intervals'] is True
            local=uno.getComponentContext();resolver=local.ServiceManager.createInstanceWithContext('com.sun.star.bridge.UnoUrlResolver',local)
            for _ in range(100):
                if lp.poll() is not None:raise RuntimeError('Writer exited before UNO bridge started')
                try:context=resolver.resolve(f'uno:socket,host=127.0.0.1,port={uno_port};urp;StarOffice.ComponentContext');break
                except Exception:time.sleep(.1)
            else:raise RuntimeError('LibreOffice UNO bridge failed to start')
            desktop=context.ServiceManager.createInstanceWithContext('com.sun.star.frame.Desktop',context)
            doc=desktop.loadComponentFromURL('private:factory/swriter','_blank',0,(prop('Hidden',True),))
            text=doc.Text;text.String='Unrelated paragraph.\nCitation: ';cursor=text.createTextCursor();cursor.gotoEnd(False);doc.getCurrentController().select(cursor)
            assert adapter.refresh_document(doc)==0 and not doc.getDocumentProperties().getUserDefinedProperties().getPropertySetInfo().hasPropertyByName(adapter.KEY)
            snap=adapter.dialog_context(doc);adapter.check_dialog_context(doc,snap)
            moved=text.createTextCursor();moved.gotoStart(False);doc.getCurrentController().select(moved)
            try:adapter.check_dialog_context(doc,snap)
            except ValueError as e:assert 'selection changed' in str(e)
            else:raise AssertionError('modal cursor move not detected')
            cursor=text.createTextCursor();cursor.gotoEnd(False);doc.getCurrentController().select(cursor)
            print('Actual Writer native cursor modal guard PASS',flush=True)

            if not fixture_citations:
                saved_call=adapter.call
                def fail_first(*a):raise RuntimeError('controlled initial render failure')
                adapter.call=fail_first
                try:
                    try:adapter.insert_document(doc,[{'unit_id':unit}])
                    except RuntimeError as ex:assert 'controlled initial' in str(ex)
                    else:raise AssertionError('failed insert mutated document')
                finally:adapter.call=saved_call
                assert not adapter.ordered(doc) and not doc.getDocumentProperties().getUserDefinedProperties().getPropertySetInfo().hasPropertyByName(adapter.KEY) and doc.Text.String=='Unrelated paragraph.\nCitation: '
                selected=text.createTextCursor();assert selected.goRight(9,True);prior_text=doc.Text.String
                try:adapter.insert_document(doc,[{'unit_id':unit}],selected)
                except ValueError as ex:assert 'without selecting' in str(ex)
                else:raise AssertionError('selected user text would be overwritten')
                assert doc.Text.String==prior_text and not adapter.ordered(doc)
            cid=adapter.insert_document(doc,[{'unit_id':unit,'locator':'42','label':'page'}]);first=adapter.PREFIX+cid
            assert adapter.refresh_document(doc)==1
            assert doc.getBookmarks().getByName(first).getAnchor().String==expected_apa
            print('APA live citation:',repr(expected_apa),flush=True)
            cursor=text.createTextCursor();cursor.gotoEnd(False);cursor.setString('\nReferences: ');cursor.gotoEnd(False);doc.getCurrentController().select(cursor);assert adapter.bibliography_document(doc)==1
            # Real CSL journal emphasis is applied to native Writer characters,
            # not HTML source pasted into a document.
            assert adapter.refresh_document(doc)==1
            assert_journal_style(doc,True)
            if pandoc:assert '2022–2023' in doc.getBookmarks().getByName(adapter.BIB).getAnchor().String
            state=adapter.state(doc);after=dict(state,revision=state['revision']+1,style='ieee');assert adapter.mutate_existing(doc,state,after)==1
            assert adapter.refresh_document(doc)==1
            print('IEEE live citation:',repr(doc.getBookmarks().getByName(first).getAnchor().String),flush=True)
            assert doc.getBookmarks().getByName(first).getAnchor().String=='[1, p. 42]'
            assert 'Independent evidence' in doc.getBookmarks().getByName(adapter.BIB).getAnchor().String
            if pandoc:assert 'Nov. 2022–Feb. 2023' in doc.getBookmarks().getByName(adapter.BIB).getAnchor().String
            if fixture_citations:assert_journal_style(doc,False)
            path=root/'fixture.odt';doc.storeAsURL(path.as_uri(),(prop('FilterName','writer8'),));doc.close(True);doc=None
            original_sha=hashlib.sha256(path.read_bytes()).hexdigest()
            doc=desktop.loadComponentFromURL(path.as_uri(),'_blank',0,(prop('Hidden',True),))
            assert 'Unrelated paragraph.' in doc.Text.String
            assert adapter.state(doc)['revision']==3
            assert adapter.refresh_document(doc)==1
            print('IEEE live citation:',repr(doc.getBookmarks().getByName(first).getAnchor().String),flush=True)
            assert doc.getBookmarks().getByName(first).getAnchor().String=='[1, p. 42]'
            if fixture_citations:
                assert 'Second entry' in doc.getBookmarks().getByName(adapter.BIB).getAnchor().String
                assert_journal_style(doc,False)
            if not fixture_citations:
                # Real edit after reopen and locked revision change. A failed
                # service response must change neither native text nor state.
                def selection_for(name):
                    a=doc.getBookmarks().getByName(name).getAnchor();return doc.Text.createTextCursorByRange(a.getStart())
                prior=doc.Text.String;prior_state=adapter.state(doc)
                saved_call=adapter.call
                def render_fail(*args):raise RuntimeError('controlled fixture render failure')
                adapter.call=render_fail
                try:
                    try:adapter.edit_document(doc,[{'unit_id':unit,'locator':'77','label':'page'}],selection_for(first))
                    except RuntimeError as ex:assert 'controlled fixture' in str(ex)
                    else:raise AssertionError('failed render applied')
                finally:adapter.call=saved_call
                assert doc.Text.String==prior and adapter.state(doc)==prior_state
                # Force a partial native Writer mutation then fail before the
                # second replacement: adapter must undo only its own group.
                saved_replace=adapter.replace_bookmark;count=[0]
                def replace_fail(*args):
                    count[0]+=1
                    if count[0]==2:raise RuntimeError('controlled fixture anchor failure')
                    return saved_replace(*args)
                adapter.replace_bookmark=replace_fail
                try:
                    try:adapter.edit_document(doc,[{'unit_id':unit,'locator':'77','label':'page'}],selection_for(first))
                    except RuntimeError as ex:assert 'controlled fixture anchor' in str(ex),ex
                    else:raise AssertionError('failed native anchor applied')
                finally:adapter.replace_bookmark=saved_replace
                assert doc.Text.String==prior and adapter.state(doc)==prior_state
                # Preserve exact noncanonical JSON, not just its semantic fields,
                # when a multi-anchor edit fails after native property storage.
                props=doc.getDocumentProperties().getUserDefinedProperties()
                raw=json.dumps(prior_state,ensure_ascii=False,indent=2)
                props.setPropertyValue(adapter.KEY,raw)
                before_names=adapter.ordered(doc)
                before_anchors=[doc.getBookmarks().getByName(n).getAnchor().String for n in before_names]
                saved_save=adapter.save_state
                def edit_property_fail(doc_,state_):
                    saved_save(doc_,state_)
                    raise RuntimeError('controlled edit property failure')
                adapter.save_state=edit_property_fail
                try:
                    try:adapter.edit_document(doc,[{'unit_id':unit,'locator':'77','label':'page'}],selection_for(first))
                    except RuntimeError as ex:assert str(ex)=='controlled edit property failure',str(ex)
                    else:raise AssertionError('Failed edit property committed')
                finally:adapter.save_state=saved_save
                assert props.getPropertyValue(adapter.KEY)==raw and doc.Text.String==prior
                assert adapter.ordered(doc)==before_names
                assert [doc.getBookmarks().getByName(n).getAnchor().String for n in before_names]==before_anchors
                # A semantically equal but byte-different concurrent property
                # edit invalidates the rendered result before any range mutation.
                new_raw=json.dumps(prior_state,ensure_ascii=False,separators=(',',':'))
                def replace_raw_during_render(*args):
                    result=saved_call(*args)
                    props.setPropertyValue(adapter.KEY,new_raw)
                    return result
                adapter.call=replace_raw_during_render
                try:
                    try:adapter.refresh_document(doc)
                    except ValueError as ex:assert 'Document changed during render' in str(ex)
                    else:raise AssertionError('Stale raw property refresh applied')
                finally:adapter.call=saved_call
                assert props.getPropertyValue(adapter.KEY)==new_raw and doc.Text.String==prior
                assert adapter.ordered(doc)==before_names
                assert [doc.getBookmarks().getByName(n).getAnchor().String for n in before_names]==before_anchors
                print('Actual Writer edit property failure exact raw-state/body/anchors rollback and concurrent raw-property refresh rejection PASS',flush=True)
                assert adapter.edit_document(doc,[{'unit_id':unit,'locator':'77','label':'page'}],selection_for(first))==1
                assert doc.getBookmarks().getByName(first).getAnchor().String=='[1, p. 77]'
                # Add a second actual native reference, then remove the first:
                # the remaining citation must renumber and bibliography drop
                # only the removed reference, preserving adjacent user text.
                second=adapter.call('items?q=Secondary')['items'];assert len(second)==1;other=second[0]['id']
                assert adapter.edit_document(doc,[{'unit_id':other,'locator':'77','label':'page'}],selection_for(first))==1
                bib=doc.getBookmarks().getByName(adapter.BIB).getAnchor().String;assert 'Secondary reference' in bib and 'Independent evidence' not in bib
                assert adapter.edit_document(doc,[{'unit_id':unit,'locator':'77','label':'page'}],selection_for(first))==1
                bib=doc.getBookmarks().getByName(adapter.BIB).getAnchor().String;assert 'Independent evidence' in bib and 'Secondary reference' not in bib
                cursor=doc.Text.createTextCursor();cursor.gotoEnd(False);cursor.setString('\nAnother citation: ');cursor.gotoEnd(False);doc.getCurrentController().select(cursor)
                sid=adapter.insert_document(doc,[{'unit_id':other,'locator':'9','label':'page'}]);second_name=adapter.PREFIX+sid
                assert doc.getBookmarks().getByName(second_name).getAnchor().String=='[2, p. 9]'
                assert adapter.remove_document(doc,selection_for(first))==1
                assert not doc.getBookmarks().hasByName(first) and '[1, p. 77]' not in doc.Text.String
                assert doc.getBookmarks().getByName(second_name).getAnchor().String=='[1, p. 9]'
                bib=doc.getBookmarks().getByName(adapter.BIB).getAnchor().String
                assert 'Secondary reference' in bib and 'Independent evidence' not in bib
                assert 'Unrelated paragraph.' in doc.Text.String and 'Citation: ' in doc.Text.String and 'Another citation: ' in doc.Text.String
                assert hashlib.sha256(path.read_bytes()).hexdigest()==original_sha
                # Verify the changed state can be persisted to a new file and
                # re-opened, leaving the first saved input exact.
                output=root/'updated.odt';doc.storeAsURL(output.as_uri(),(prop('FilterName','writer8'),));doc.close(True);doc=desktop.loadComponentFromURL(output.as_uri(),'_blank',0,(prop('Hidden',True),))
                assert adapter.refresh_document(doc)==1 and doc.getBookmarks().getByName(second_name).getAnchor().String=='[1, p. 9]'
                assert hashlib.sha256(path.read_bytes()).hexdigest()==original_sha
                print('Actual Writer render-first insert, selected user text refusal, locator/reference change, render failure refusal, partial native anchor failure rollback, remove/renumber, bibliography refresh, new output reopen, original hash unchanged PASS',flush=True)
                anchor=doc.getBookmarks().getByName(second_name).getAnchor();selection=doc.Text.createTextCursorByRange(anchor.getStart());assert selection.goRight(1,False)
                # Fail after the actual property write, not merely before
                # mutation: rollback must restore the native removed bookmark,
                # exact property bytes, and every unrelated body character.
                before_text=doc.Text.String;before_names=adapter.ordered(doc)
                props=doc.getDocumentProperties().getUserDefinedProperties()
                before_raw=props.getPropertyValue(adapter.KEY)
                save=adapter.save_state
                def fail_after_property(doc_,state_):
                    save(doc_,state_)
                    raise RuntimeError('controlled unlink property failure')
                adapter.save_state=fail_after_property
                try:
                    try:adapter.unlink_document(doc,selection)
                    except RuntimeError as ex:assert str(ex)=='controlled unlink property failure',str(ex)
                    else:raise AssertionError('Failed unlink committed')
                finally:adapter.save_state=save
                assert doc.Text.String==before_text and adapter.ordered(doc)==before_names
                assert props.getPropertyValue(adapter.KEY)==before_raw
                assert doc.getBookmarks().getByName(second_name).getAnchor().String=='[1, p. 9]'
                anchor=doc.getBookmarks().getByName(second_name).getAnchor();selection=doc.Text.createTextCursorByRange(anchor.getStart());assert selection.goRight(1,False)
                unlinked=adapter.unlink_document(doc,selection);assert unlinked['warning'] is None and unlinked['displayed_text']=='[1, p. 9]'
                print('Actual Writer unlink property-failure rollback exact text/anchor/raw state PASS',flush=True)
                assert not adapter.state(doc)['clusters'] and '[1, p. 9]' in doc.Text.String
                assert doc.getBookmarks().getByName(adapter.BIB).getAnchor().String==''
                # A local unlink remains usable when the local connector is
                # unavailable. Explicitly unlink a non-empty bibliography,
                # preserve its rendered text, retain the citation, and report
                # the unsuccessful optional refresh instead of rolling back.
                cursor=doc.Text.createTextCursor();cursor.gotoEnd(False);cursor.setString('\nOffline unlink: ');cursor.gotoEnd(False)
                third=adapter.insert_document(doc,[{'unit_id':unit}],cursor)
                bib=doc.getBookmarks().getByName(adapter.BIB).getAnchor()
                bib_text=bib.String;assert 'Independent evidence' in bib_text
                selected_bib=doc.Text.createTextCursorByRange(bib.getStart());assert selected_bib.goRight(1,False)
                raw=props.getPropertyValue(adapter.KEY);bad=adapter.state(doc);bad['clusters'].clear();adapter.save_state(doc,bad)
                try:
                    before_body=doc.Text.String;before_names=adapter.ordered(doc)
                    try:adapter.unlink_document(doc,selected_bib)
                    except ValueError as ex:assert 'Missing linked citation metadata' in str(ex)
                    else:raise AssertionError('Orphaned metadata did not fail closed')
                    assert doc.Text.String==before_body and adapter.ordered(doc)==before_names and adapter.state(doc)==bad
                finally:props.setPropertyValue(adapter.KEY,raw)
                saved_call=adapter.call;adapter.call=render_fail
                try:offline=adapter.unlink_document(doc,selected_bib)
                finally:adapter.call=saved_call
                assert offline['warning']=='controlled fixture render failure' and offline['updated'] is None
                assert offline['displayed_text']==bib_text and bib_text in doc.Text.String
                assert not doc.getBookmarks().hasByName(adapter.BIB)
                assert list(adapter.state(doc)['clusters'])==[third]
                assert adapter.refresh_document(doc)==1
                print('Actual Writer orphan unlink refusal and offline bibliography unlink retained exact displayed text/state PASS',flush=True)
                # Cluster-level Unicode affixes and per-reference purpose,
                # preserving exact citation identity across a new save/reopen.
                third_name=adapter.PREFIX+third
                old_state=adapter.state(doc);refs=old_state['clusters'][third]['items']
                refs=[adapter.edit_reference_options(refs[0],'12','page','prose')]
                affixes=adapter.citation_affixes('参见 & < ',' > 补注')
                assert adapter.edit_document(doc,refs,selection_for(third_name),affixes=affixes)==1
                edited=adapter.state(doc);assert edited['revision']==old_state['revision']+1
                assert edited['clusters'][third]=={'id':third,'items':refs,**affixes}
                rendered=doc.getBookmarks().getByName(third_name).getAnchor().String
                assert rendered.startswith(affixes['prefix']) and rendered.endswith(affixes['suffix'])
                assert 'Unrelated paragraph.' in doc.Text.String
                assert adapter.refresh_document(doc)==1
                assert doc.getBookmarks().getByName(third_name).getAnchor().String==rendered
                affixed_path=root/'affixed.odt';doc.storeAsURL(affixed_path.as_uri(),(prop('FilterName','writer8'),));doc.close(True)
                doc=desktop.loadComponentFromURL(affixed_path.as_uri(),'_blank',0,(prop('Hidden',True),))
                assert adapter.state(doc)==edited and adapter.refresh_document(doc)==1
                assert doc.getBookmarks().getByName(third_name).getAnchor().String==rendered
                assert hashlib.sha256(path.read_bytes()).hexdigest()==original_sha
                print('Actual Writer citation affixes and narrative purpose, exact ID/locator/refresh/reopen and original unchanged PASS',flush=True)
                return
            # Real unlink preserves rendered text and removes only the managed
            # bookmark and its stored cluster, then updates remaining bibliography.
            anchor=doc.getBookmarks().getByName(first).getAnchor()
            selection=doc.Text.createTextCursorByRange(anchor.getStart());assert selection.goRight(1,False)
            unlinked=adapter.unlink_document(doc,selection)
            assert unlinked['warning'] is None,unlinked
            assert unlinked['displayed_text']=='[1, p. 42]'
            assert not doc.getBookmarks().hasByName(first)
            assert '[1, p. 42]' in doc.Text.String
            assert 'Unrelated paragraph.' in doc.Text.String
            assert not adapter.state(doc)['clusters']
            if fixture_citations:
                print('Actual UNO Writer insert/refresh/rich mark clearing/reopen/unlink passed with fixture citation responses (not the native connector)')
            elif pandoc:
                assert doc.getBookmarks().getByName(adapter.BIB).getAnchor().String==''
                print('Actual UNO Writer interval APA/IEEE insertion, native italic mark, save/reopen, unlink and empty bibliography through actual operator-selected local Pandoc connector passed')
            else:print('Actual UNO Writer insert/refresh/native CSL journal italics/reopen/unlink + native citation service passed')
        except BaseException:
            if lp.poll() is not None and lp.stderr is not None:
                print('Writer stderr:',lp.stderr.read().decode('utf-8','replace'),flush=True)
            raise
        finally:
            if doc is not None:
                try:doc.close(True)
                except Exception:pass
            for k,v in old.items():
                if v is None:os.environ.pop(k,None)
                else:os.environ[k]=v
            adapter.call=original_call
            for p in (lp,cp):
                if p is None:continue
                p.terminate()
                try:p.wait(timeout=5)
                except subprocess.TimeoutExpired:p.kill();p.wait()
if __name__=='__main__':
    parser=argparse.ArgumentParser(description=__doc__);parser.add_argument('executable',nargs='?');parser.add_argument('--soffice',default='soffice');parser.add_argument('--fixture-citations',action='store_true',help='Test real Writer document actions using deterministic citation responses instead of native connector');parser.add_argument('--separate-runtime',action='store_true',help='Remove UNO client loader paths from Writer child process');parser.add_argument('--pandoc',help='Explicit trusted local Pandoc executable; test actual interval citation backend');a=parser.parse_args();run(a.executable,a.soffice,a.fixture_citations,a.separate_runtime,a.pandoc)
