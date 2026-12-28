import json,tempfile,unittest
from pathlib import Path
from lit_google_docs import update,read_state,insert_requests,PREFIX,BIB
class MockDocs:
 def __init__(self):self.doc={'revisionId':'r1','body':{'content':[{'endIndex':101}]},'namedRanges':{}};self.batches=[]
 def get(self,_):return self.doc
 def batch(self,_,body):
  self.batches.append(body);assert body['writeControl']['requiredRevisionId']==self.doc['revisionId']
  for request in body['requests']:
   if 'createNamedRange' in request:
    r=request['createNamedRange'];self.doc['namedRanges'][r['name']]={'namedRanges':[{'namedRangeId':'mark-'+r['name'],'ranges':[r['range']]}]}
   if 'deleteNamedRange' in request:
    r=request['deleteNamedRange'];name=next(k for k,v in self.doc['namedRanges'].items() if v['namedRanges'][0]['namedRangeId']==r['namedRangeId']);del self.doc['namedRanges'][name]
  self.doc['revisionId']='r'+str(len(self.batches)+1)
class MockBridge:
 def render(self,req):return {'api_version':1,'document_id':req['document_id'],'document_revision':req['document_revision'],'clusters':[{'id':x['id'],'text':{'plain':'[1]'}} for x in req['clusters']],'bibliography':[{'text':{'plain':'Bibliography entry'}}]}
class TestDocs(unittest.TestCase):
 def test_insert_refresh_bib_unlink(self):
  with tempfile.TemporaryDirectory() as d:
   path=Path(d)/'state.json';docs=MockDocs();bridge=MockBridge()
   update(docs,bridge,'doc',path,'insert',unit_ids=['A'],index=10)
   cid=next(iter(read_state(path,'doc')['clusters']));self.assertIn(PREFIX+cid,docs.doc['namedRanges']);self.assertEqual(docs.batches[-1]['requests'][0]['insertText']['text'],'[1]')
   update(docs,bridge,'doc',path,'refresh',style='apa');self.assertIn('replaceNamedRangeContent',docs.batches[-1]['requests'][0]);self.assertEqual(docs.batches[-1]['writeControl']['requiredRevisionId'],'r2')
   update(docs,bridge,'doc',path,'bibliography',index=80);self.assertIn(BIB,docs.doc['namedRanges'])
   update(docs,bridge,'doc',path,'unlink',cluster=cid);self.assertNotIn(PREFIX+cid,docs.doc['namedRanges']);self.assertEqual(read_state(path,'doc')['clusters'],{})
   self.assertEqual(insert_requests('x',5,'😀',None)[1]['createNamedRange']['range']['endIndex'],7)
if __name__=='__main__':unittest.main()
