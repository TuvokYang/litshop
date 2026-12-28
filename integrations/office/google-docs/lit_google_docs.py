#!/usr/bin/env python3
"""Live Google Docs citation adapter with real, user-authorized Docs API.

The native Lit citation service stays local. Google receives only the selected
citation/bibliography text when you explicitly invoke a document command.
OAuth client credentials must be supplied by the user; no fake login server,
embedded secret, token logging, or automatic cloud authentication.
"""
import argparse,json,os,tempfile,uuid,urllib.request,urllib.parse
from pathlib import Path
PREFIX='lit:cite:';BIB='lit:bibliography';SCOPES=['https://www.googleapis.com/auth/documents']
class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self,*args,**kwargs):raise ValueError('Local connector redirect denied')
class LocalBridge:
    def __init__(self,url,token):
        u=urllib.parse.urlsplit(url)
        if u.scheme not in ('http','https') or u.hostname not in ('localhost','127.0.0.1') or u.username or u.password or u.path not in ('','/') or u.query or u.fragment:raise ValueError('Only localhost bridge allowed')
        if not token or len(token)<32:raise ValueError('Set LIT_CITATION_TOKEN')
        self.url=url.rstrip('/');self.token=token
    def call(self,path,body=None):
        req=urllib.request.Request(self.url+'/v1/'+path,headers={'Authorization':'Bearer '+self.token,'Content-Type':'application/json'},data=None if body is None else json.dumps(body,ensure_ascii=False).encode('utf-8'))
        with urllib.request.build_opener(NoRedirect()).open(req,timeout=40) as res:return json.loads(res.read(32*1024*1024))
    def render(self,request):return self.call('render',request)
    def search(self,q):return self.call('items?q='+urllib.parse.quote(q))['items']
class DocsBackend:
    def __init__(self,service):self.service=service
    def get(self,document_id):return self.service.documents().get(documentId=document_id,includeTabsContent=True).execute()
    def batch(self,document_id,body):return self.service.documents().batchUpdate(documentId=document_id,body=body).execute()

def authorize(client_file=None,access_token=None):
    # Real Google installed-application OAuth; the official consent page and
    # redirect are handled by the Google Auth library. The token stays in memory.
    from googleapiclient.discovery import build
    if access_token:
        from google.oauth2.credentials import Credentials
        creds=Credentials(token=access_token,scopes=SCOPES)
    else:
        if not client_file:raise ValueError('Provide --oauth-client (your installed-app client JSON) or an explicitly authorized access token')
        from google_auth_oauthlib.flow import InstalledAppFlow
        flow=InstalledAppFlow.from_client_secrets_file(client_file,SCOPES);creds=flow.run_local_server(port=0)
    return DocsBackend(build('docs','v1',credentials=creds,cache_discovery=False))

def read_state(path,doc_id,style='apa'):
    path=Path(path)
    if path.exists():
        value=json.loads(path.read_text('utf-8'))
        if value.get('document_id')!=doc_id:raise ValueError('State belongs to another Google document')
        return value
    return {'document_id':doc_id,'revision':0,'style':style,'locale':None,'clusters':{}}
def save_state(path,state):
    path=Path(path);path.parent.mkdir(parents=True,exist_ok=True);fd,t=tempfile.mkstemp(prefix='.lit-doc-state-',dir=path.parent)
    try:
        with os.fdopen(fd,'w',encoding='utf-8') as f:json.dump(state,f,ensure_ascii=False,indent=2);f.flush();os.fsync(f.fileno())
        os.replace(t,path)
    finally:
        if os.path.exists(t):os.unlink(t)

def unpack_document(doc):
    revision=doc.get('revisionId')
    if not revision:raise ValueError('Google Docs did not provide an editable revision ID')
    tabs=doc.get('tabs');tab_id=None
    if tabs:
        if len(tabs)!=1 or tabs[0].get('childTabs'):raise ValueError('Multi-tab documents are not yet supported; choose a single-tab document')
        tab=tabs[0];tab_id=tab['tabProperties']['tabId'];payload=tab['documentTab']
    else:payload=doc
    groups=payload.get('namedRanges',{});marks={}
    for name,group in groups.items():
        if name!=BIB and not name.startswith(PREFIX):continue
        values=group.get('namedRanges',[])
        if len(values)!=1 or len(values[0].get('ranges',[]))!=1:raise ValueError('Duplicate/discontinuous linked citation range '+name)
        r=values[0]['ranges'][0]
        if r.get('segmentId'):raise ValueError('Only main-body citation ranges are supported')
        marks[name]={'id':values[0]['namedRangeId'],'start':r['startIndex'],'end':r['endIndex']}
    body=payload.get('body',{}).get('content',[])
    end=max([e.get('endIndex',1) for e in body] or [1])-1
    return revision,tab_id,marks,end

def ordered_clusters(state,marks,insert=None):
    pairs=[(r['start'],name[len(PREFIX):]) for name,r in marks.items() if name.startswith(PREFIX)]
    if insert:pairs.append(insert)
    clusters=[]
    for _,cid in sorted(pairs):
        if cid not in state['clusters']:raise ValueError('Missing local metadata for linked citation '+cid+'; recover the document state JSON')
        clusters.append(state['clusters'][cid])
    return clusters

def render_result(bridge,state,marks,insert=None):
    request={'api_version':1,'document_id':state['document_id'],'document_revision':state['revision'],'style':state['style'],'locale':state.get('locale'),'clusters':ordered_clusters(state,marks,insert)}
    out=bridge.render(request)
    if out.get('api_version')!=1 or out.get('document_id')!=request['document_id'] or out.get('document_revision')!=request['document_revision'] or [c['id'] for c in out['clusters']]!=[c['id'] for c in request['clusters']]:raise ValueError('Stale or invalid local citation response')
    v={PREFIX+c['id']:c['text']['plain'] for c in out['clusters']};v[BIB]='\n'.join(x['text']['plain'] for x in out['bibliography']);return v

def replacement_requests(marks,values,tab_id=None):
    req=[]
    for name,r in marks.items():
        if name not in values:raise ValueError('Missing rendered range '+name)
        payload={'namedRangeId':r['id'],'text':values[name] or '\u200b'}
        if tab_id:payload['tabsCriteria']={'tabIds':[tab_id]}
        req.append({'replaceNamedRangeContent':payload})
    return req

def insert_requests(name,index,text,tab_id):
    if not text:text='\u200b'
    loc={'index':index};rng={'startIndex':index,'endIndex':index+len(text.encode('utf-16-le'))//2}
    if tab_id:loc['tabId']=tab_id;rng['tabId']=tab_id
    return [{'insertText':{'location':loc,'text':text}},{'createNamedRange':{'name':name,'range':rng}}]

def check_index(index,end,marks):
    if not 1<=index<=end:raise ValueError(f'Insertion index must be in [1,{end}] Google UTF-16 units')
    if any(r['start']<=index<=r['end'] for r in marks.values()):raise ValueError('Insertion point overlaps a linked range; choose another position')

def update(backend,bridge,doc_id,state_path,command,unit_ids=None,index=None,locator=None,label='page',style=None,locale=None,cluster=None):
    state=read_state(state_path,doc_id,style or 'apa');doc=backend.get(doc_id);revision,tab,marks,end=unpack_document(doc)
    state['revision']+=1
    if style:state['style']=style
    if locale is not None:state['locale']=locale
    requests=[]
    if command=='unlink':
        name=cluster if cluster==BIB else PREFIX+(cluster or '')
        if name not in marks:raise ValueError('Linked citation range not found')
        req={'namedRangeId':marks[name]['id']}
        if tab:req['tabsCriteria']={'tabIds':[tab]}
        # Removing a named range preserves the displayed document contents.
        requests=[{'deleteNamedRange':req}]
        if name.startswith(PREFIX):state['clusters'].pop(name[len(PREFIX):],None)
        remaining={k:v for k,v in marks.items() if k!=name}
        if remaining:requests.extend(replacement_requests(remaining,render_result(bridge,state,remaining),tab))
        body={'requests':requests,'writeControl':{'requiredRevisionId':revision}}
        backend.batch(doc_id,body);save_state(state_path,state)
        return {'unlinked':name}
    if command=='insert':
        if not unit_ids:raise ValueError('At least one unit ID required')
        if index is None:raise ValueError('Explicit Google Docs UTF-16 insertion index required')
        check_index(index,end,marks);cid=uuid.uuid4().hex;refs=[{'unit_id':i} for i in unit_ids]
        if locator:refs[0].update({'label':label,'locator':locator})
        state['clusters'][cid]={'id':cid,'items':refs};values=render_result(bridge,state,marks,(index,cid));requests=insert_requests(PREFIX+cid,index,values[PREFIX+cid],tab)+replacement_requests(marks,values,tab)
    elif command=='bibliography' and BIB not in marks:
        if index is None:index=end
        check_index(index,end,marks);values=render_result(bridge,state,marks);requests=insert_requests(BIB,index,values[BIB],tab)+replacement_requests(marks,values,tab)
    elif command in ('refresh','bibliography'):
        values=render_result(bridge,state,marks);requests=replacement_requests(marks,values,tab)
    else:raise ValueError('Unknown command')
    # Write mapping before remote mutation: a successful named range must never
    # be orphaned by a crash after batchUpdate. A failed batch leaves only an
    # unused state record, which refresh ignores until an actual range exists.
    save_state(state_path,state)
    if requests:backend.batch(doc_id,{'requests':requests,'writeControl':{'requiredRevisionId':revision}})
    return {'updated':len(requests),'document_revision':state['revision']}

def main():
    p=argparse.ArgumentParser(description=__doc__);p.add_argument('--oauth-client');p.add_argument('--access-token-env',default=None,help='Name of env var with explicitly authorized Google access token');p.add_argument('--doc-id');p.add_argument('--state');p.add_argument('--bridge',default=os.environ.get('LIT_CITATION_URL','http://127.0.0.1:17654'));p.add_argument('command',choices=['search','insert','refresh','bibliography','unlink']);p.add_argument('--query',default='');p.add_argument('--unit-id',action='append');p.add_argument('--index',type=int);p.add_argument('--locator');p.add_argument('--label',default='page');p.add_argument('--style');p.add_argument('--locale');p.add_argument('--cluster');a=p.parse_args()
    bridge=LocalBridge(a.bridge,os.environ.get('LIT_CITATION_TOKEN'))
    if a.command=='search':print(json.dumps(bridge.search(a.query),ensure_ascii=False,indent=2));return
    if not a.doc_id or not a.state:raise ValueError('--doc-id and --state are required for document mutations')
    backend=authorize(a.oauth_client,os.environ.get(a.access_token_env) if a.access_token_env else None)
    print(json.dumps(update(backend,bridge,a.doc_id,a.state,a.command,a.unit_id,a.index,a.locator,a.label,a.style,a.locale,a.cluster),ensure_ascii=False))
if __name__=='__main__':main()
