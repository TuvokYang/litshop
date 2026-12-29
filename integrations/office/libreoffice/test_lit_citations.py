import unittest,json,copy
from unittest.mock import patch
from types import SimpleNamespace
import litshop_citations as adapter
from litshop_citations import make_request,validate,inline_runs,formatted_result
class TestWriter(unittest.TestCase):
 def test_order_revision(self):
  state={'document_id':'d','revision':2,'style':'ieee','clusters':{'a':{'id':'a','items':[{'unit_id':'A'}]},'b':{'id':'b','items':[{'unit_id':'B'}]}}}
  request=make_request(state,['lit:cite:b','lit:bibliography','lit:cite:a']);self.assertEqual([x['id'] for x in request['clusters']],['b','a'])
  validate(request,{'api_version':1,'document_id':'d','document_revision':2,'clusters':request['clusters']})
  with self.assertRaises(ValueError):validate(request,{'api_version':1,'document_id':'d','document_revision':1,'clusters':request['clusters']})
  with self.assertRaises(ValueError):make_request(state,['lit:cite:b','lit:cite:b'])
  with self.assertRaisesRegex(ValueError,'missing bookmarks'):make_request(state,['lit:cite:b'])
 def test_affixes_and_reference_options(self):
  original={'unit_id':'A','locator':'42','label':'page','purpose':'author','retained':'metadata'}
  updated=adapter.edit_reference_options(original,' 2–3 ','chapter','prose')
  self.assertEqual(updated,{'unit_id':'A','locator':'2–3','label':'chapter','purpose':'prose','retained':'metadata'})
  self.assertEqual(original['locator'],'42')
  self.assertEqual(adapter.edit_reference_options(updated,'','','normal'),{'unit_id':'A','retained':'metadata'})
  self.assertEqual(adapter.citation_affixes('参见 & < ',' > 补注'),{'prefix':'参见 & < ','suffix':' > 补注'})
  for value in ['字'*342,'invalid\nline']:
   with self.assertRaises(ValueError):adapter.citation_affixes(value,'')
  with self.assertRaises(ValueError):adapter.edit_reference_options(original,'3','chapter','unknown')
 def test_update_affixes_preserves_cluster_identity(self):
  original={'document_id':'d','revision':4,'style':'apa','clusters':{'a':{'id':'a','items':[{'unit_id':'A'},{'unit_id':'B'}],'note_number':7,'prefix':'old ','suffix':' old'}}}
  refs=copy.deepcopy(original['clusters']['a']['items']);refs[1]=adapter.edit_reference_options(refs[1],'3','section','prose')
  with patch.object(adapter,'state',return_value=original),patch.object(adapter,'selected_bookmark',return_value='lit:cite:a'),patch.object(adapter,'mutate_existing') as mutate:
   adapter.edit_document(object(),refs,affixes={'prefix':'see ','suffix':''})
   _,before,after=mutate.call_args.args
   self.assertEqual(before,original);self.assertEqual(after['revision'],5)
   self.assertEqual(after['clusters']['a'],{'id':'a','items':refs,'note_number':7,'prefix':'see ','suffix':''})
   self.assertEqual(original['clusters']['a']['items'][1],{'unit_id':'B'})
   adapter.edit_document(object(),refs)
   self.assertEqual(mutate.call_args.args[2]['clusters']['a']['prefix'],'old ')
 def test_dialog_context_rejects_document_or_cursor_change(self):
  before=('raw','body',[('lit:cite:a','[1]')],10,10,'')
  doc=SimpleNamespace(Text=SimpleNamespace(compareRegionStarts=lambda a,b:(a>b)-(a<b)))
  for changed in [('raw','changed',before[2],10,10,''),('raw','body',before[2],12,12,''),('different','body',before[2],10,10,''),('raw','body',[('lit:cite:a','[2]')],10,10,'')]:
   with patch.object(adapter,'dialog_context',return_value=changed):
    with self.assertRaisesRegex(ValueError,'Document or selection changed'):adapter.check_dialog_context(doc,before)
  with patch.object(adapter,'dialog_context',return_value=before):adapter.check_dialog_context(doc,before)
 def test_insert_dialog_cancel_never_mutates_and_success_preserves_spaces(self):
  doc=object();options=['query','1','42','参见 & < ',' > 补注']
  for values in [options[:-1]+[None],options]:
   with patch.object(adapter,'document',return_value=doc),patch.object(adapter,'dialog_context',return_value='bound'),patch.object(adapter,'check_dialog_context') as check,patch.object(adapter,'input_dialog',side_effect=values),patch.object(adapter,'call',return_value={'items':[{'id':'A','title':'Fixture'}]}),patch.object(adapter,'insert_document') as insert,patch.object(adapter,'notify'):
    adapter.insert_citation()
    if values[-1] is None:insert.assert_not_called();check.assert_not_called()
    else:
     check.assert_called_once_with(doc,'bound')
     insert.assert_called_once_with(doc,[{'unit_id':'A','locator':'42','label':'page'}],prefix='参见 & < ',suffix=' > 补注')
 def test_cluster_editor_all_operations_and_cancel(self):
  original={'id':'a','note_number':7,'items':[{'unit_id':'A','retained':'metadata'},{'unit_id':'B'}],'prefix':'old '}
  results={'items':[{'id':'A','title':'Alpha'},{'id':'B','title':'Beta'}],'unavailable':[]}
  picks=[(0,1),(0,),(1,4),(0,),(2,0),(1,3),(0,2),(0,),(0,5),(0,6)]
  # A,B -> A,C,B -> C,A,B -> edit B -> C,B -> D,B -> affixes -> Apply.
  strings=['Gamma query','8','section','prose','Delta query','参见 ',' suffix']
  def call(path):
   if path.startswith('items?id='):return results
   if path=='items?q=Gamma%20query':return {'items':[{'id':'C','title':'Gamma'}]}
   if path=='items?q=Delta%20query':return {'items':[{'id':'D','title':'Delta'}]}
   raise AssertionError(path)
  with patch.object(adapter,'call',side_effect=call),patch.object(adapter,'check_dialog_context'),patch.object(adapter,'_choose_lists',side_effect=picks),patch.object(adapter,'input_dialog',side_effect=strings):
   output=adapter._edit_cluster(object(),original,'bound')
  self.assertEqual(output,([{'unit_id':'D'},{'unit_id':'B','locator':'8','label':'section','purpose':'prose'}],{'prefix':'参见 ','suffix':' suffix'}))
  self.assertEqual(original,{'id':'a','note_number':7,'items':[{'unit_id':'A','retained':'metadata'},{'unit_id':'B'}],'prefix':'old '})
  with patch.object(adapter,'call',return_value=results),patch.object(adapter,'check_dialog_context'),patch.object(adapter,'_choose_lists',side_effect=[(0,3),None]):
   self.assertIsNone(adapter._edit_cluster(object(),original,'bound'))
  self.assertEqual(len(original['items']),2)
 def test_cluster_editor_exact_lookup_and_stale_dispatch(self):
  cluster={'id':'a','items':[{'unit_id':'A'},{'unit_id':'A'},{'unit_id':'B'}]}
  expected={'items':[{'id':'A','title':'Alpha'}],'unavailable':['B']}
  with patch.object(adapter,'call',return_value=expected) as lookup:
   self.assertEqual(adapter._cluster_labels(cluster['items']),{'A':'Alpha'})
   lookup.assert_called_once_with('items?id=A&id=B')
  for bad in [{'items':[],'unavailable':[]},{'items':[{'id':'foreign'}],'unavailable':['A','B']},{'items':[{'id':'A'}],'unavailable':['A','B']}]:
   with patch.object(adapter,'call',return_value=bad):
    with self.assertRaises(ValueError):adapter._cluster_labels(cluster['items'])
  current={'document_id':'d','revision':1,'clusters':{'a':cluster}}
  doc=object()
  output=(cluster['items'],{'prefix':'','suffix':''})
  with patch.object(adapter,'document',return_value=doc),patch.object(adapter,'state',return_value=current),patch.object(adapter,'selected_bookmark',return_value='lit:cite:a'),patch.object(adapter,'dialog_context',return_value='bound'),patch.object(adapter,'_edit_cluster',return_value=output),patch.object(adapter,'check_dialog_context',side_effect=ValueError('Document changed')),patch.object(adapter,'edit_document') as edit,patch.object(adapter,'notify') as notify:
   adapter.edit_citation()
   edit.assert_not_called();notify.assert_called_once_with('Citation command failed: Document changed')
  with patch.object(adapter,'document',return_value=doc),patch.object(adapter,'state',return_value=current),patch.object(adapter,'selected_bookmark',return_value='lit:cite:a'),patch.object(adapter,'dialog_context',return_value='bound'),patch.object(adapter,'_edit_cluster',return_value=None),patch.object(adapter,'edit_document') as edit:
   adapter.edit_citation();edit.assert_not_called()
 def test_safe_rich_inline(self):
  self.assertEqual(inline_runs({'plain':'A title & journal','html':'A <b><i>title</i></b> &amp; <u>journal</u>'}),[
    ('A ',frozenset()),('title',frozenset({'bold','italic'})),(' & ',frozenset()),('journal',frozenset({'underline'}))])
  for html in ['<script>x</script>','<i onclick="evil()">x</i>','<span style="color:red">x</span>','<sup><sub>x</sub></sup>','<i>y</i>','<i>x']:
   with self.assertRaises(ValueError):inline_runs({'plain':'x','html':html})
  self.assertEqual(formatted_result({'clusters':[],'bibliography':[{'text':{'plain':'A','html':'<i>A</i>'}},{'text':{'plain':'B','html':'B'}}]})['lit:bibliography'],
    [('A',frozenset({'italic'})),('\n',frozenset()),('B',frozenset())])
class TestWriterTransaction(unittest.TestCase):
 def setUp(self):
  self.before={'document_id':'d','revision':2,'style':'ieee','clusters':{'a':{'id':'a','items':[{'unit_id':'A'}]},'b':{'id':'b','items':[{'unit_id':'B'}]}}}
  self.after=copy.deepcopy(self.before);self.after['style']='apa';self.after['revision']=3
  self.raw=json.dumps(self.before,indent=2)
  self.props=SimpleNamespace(raw=self.raw,key=adapter.KEY)
  self.props.getPropertySetInfo=lambda:self.props
  self.props.hasPropertyByName=lambda name:self.props.raw is not None and name==self.props.key
  self.props.getPropertyValue=lambda _:self.props.raw
  self.props.setPropertyValue=lambda _,raw:setattr(self.props,'raw',raw)
  self.props.addProperty=lambda _,__,raw:setattr(self.props,'raw',raw)
  self.props.removeProperty=lambda _:setattr(self.props,'raw',None)
  self.names=['lit:cite:a','lit:cite:b','lit:bibliography']
  self.anchors={n:SimpleNamespace(String=t)for n,t in zip(self.names,['[1]','[2]','Old bibliography'])}
  self.body='User text [1] [2] Old bibliography'
  self.doc=SimpleNamespace(Text=SimpleNamespace(String=self.body))
  self.doc.getDocumentProperties=lambda:SimpleNamespace(getUserDefinedProperties=lambda:self.props)
  self.doc.getBookmarks=lambda:SimpleNamespace(getByName=lambda n:SimpleNamespace(getAnchor=lambda:self.anchors[n]))
  manager=SimpleNamespace()
  def enter(title):
   manager.title=title;manager.before={n:a.String for n,a in self.anchors.items()};manager.body=self.doc.Text.String
  def undo():
   for n,t in manager.before.items():self.anchors[n].String=t
   self.doc.Text.String=manager.body
  manager.enterUndoContext=enter;manager.leaveUndoContext=lambda:None;manager.isUndoPossible=lambda:True;manager.getCurrentUndoActionTitle=lambda:manager.title;manager.undo=undo
  self.doc.getUndoManager=lambda:manager
 def render(self,_,req):
  return {'api_version':1,'document_id':req['document_id'],'document_revision':req['document_revision'],'clusters':[{'id':c['id'],'text':{'plain':'Updated'}}for c in req['clusters']],'bibliography':[{'text':{'plain':'Updated bibliography'}}]}
 def replace(self,doc,n,runs):
  self.anchors[n].String=''.join(t for t,_ in runs);doc.Text.String='User text '+' '.join(a.String for a in self.anchors.values())
 def test_legacy_namespace_preserved_and_conflict_denied(self):
  self.props.key=adapter.LEGACY_KEY
  self.assertEqual(adapter.state(self.doc),self.before)
  adapter.save_state(self.doc,self.after)
  self.assertEqual(self.props.key,adapter.LEGACY_KEY)
  self.assertEqual(json.loads(self.props.raw),self.after)
  self.props.hasPropertyByName=lambda name:True
  with self.assertRaisesRegex(ValueError,'Conflicting citation metadata'):adapter.state(self.doc)
 def test_edit_rollback_raw_property(self):
  def write_then_fail(doc,s):
   self.props.raw=json.dumps(s);raise RuntimeError('property fault')
  with patch.object(adapter,'ordered',return_value=self.names),patch.object(adapter,'call',side_effect=self.render),patch.object(adapter,'replace_bookmark',side_effect=self.replace),patch.object(adapter,'save_state',side_effect=write_then_fail):
   with self.assertRaisesRegex(RuntimeError,'property fault'):adapter.mutate_existing(self.doc,self.before,self.after)
  self.assertEqual(self.raw,self.props.raw);self.assertEqual(self.body,self.doc.Text.String);self.assertEqual(['[1]','[2]','Old bibliography'],[a.String for a in self.anchors.values()])
 def test_refresh_reject_raw_or_body_changes_before_mutation(self):
  for body in [False,True]:
   self.props.raw=self.raw;self.doc.Text.String=self.body
   def edit_during_render(path,req):
    if body:self.doc.Text.String+=' external edit'
    else:self.props.raw=json.dumps(self.before)
    return self.render(path,req)
   with patch.object(adapter,'ordered',return_value=self.names),patch.object(adapter,'call',side_effect=edit_during_render),patch.object(adapter,'replace_bookmark') as replace:
    with self.assertRaisesRegex(ValueError,'Document changed during render'):adapter.refresh_document(self.doc)
    replace.assert_not_called()
   self.assertEqual(['[1]','[2]','Old bibliography'],[a.String for a in self.anchors.values()])
 def test_refresh_partial_failure_reverts_multiple_ranges(self):
  def replace_fail(doc,n,runs):
   if n=='lit:cite:a':raise RuntimeError('anchor fault')
   self.replace(doc,n,runs)
  with patch.object(adapter,'ordered',return_value=self.names),patch.object(adapter,'call',side_effect=self.render),patch.object(adapter,'replace_bookmark',side_effect=replace_fail):
   with self.assertRaisesRegex(RuntimeError,'anchor fault'):adapter.refresh_document(self.doc)
  self.assertEqual(self.raw,self.props.raw);self.assertEqual(self.body,self.doc.Text.String);self.assertEqual(['[1]','[2]','Old bibliography'],[a.String for a in self.anchors.values()])
if __name__=='__main__':unittest.main()
