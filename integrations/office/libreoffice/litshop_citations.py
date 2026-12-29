"""LibreOffice Python/UNO macro entrypoint. Install in user Scripts/python.
Uses actual Writer bookmarks, authorizes local read-only citation requests.
No office credential/token is stored in the document. No network except loopback.
"""
from functools import cmp_to_key
from html.parser import HTMLParser
import copy,json,os,uuid,urllib.request,urllib.parse
KEY='litshopCitationStateV1';LEGACY_KEY='LitWorkbenchCitationStateV1';PREFIX='lit:cite:';BIB='lit:bibliography'

def make_request(state,ordered_names):
    seen=set();clusters=[]
    for name in ordered_names:
        if name==BIB:continue
        if not name.startswith(PREFIX):continue
        cid=name[len(PREFIX):]
        if cid in seen:raise ValueError('Duplicate citation bookmark')
        seen.add(cid)
        if cid not in state['clusters']:raise ValueError('Missing linked citation metadata: '+cid)
        clusters.append(state['clusters'][cid])
    if seen!=set(state['clusters']):raise ValueError('Linked citation state has missing bookmarks; resolve the document before refreshing')
    return {'api_version':1,'document_id':state['document_id'],'document_revision':state['revision'],'style':state.get('style','apa'),'locale':state.get('locale'),'clusters':clusters}

def validate(request,response):
    if response.get('api_version')!=1 or response.get('document_id')!=request['document_id'] or response.get('document_revision')!=request['document_revision'] or [x['id'] for x in response['clusters']]!=[x['id'] for x in request['clusters']]:raise ValueError('Stale or invalid citation response')

class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self,*args,**kwargs):raise ValueError('Citation connector redirects are not allowed')
def call(path,data=None):
    base=os.environ.get('LIT_CITATION_URL','http://127.0.0.1:17654');parsed=urllib.parse.urlsplit(base)
    if parsed.scheme not in ('http','https') or parsed.hostname not in ('localhost','127.0.0.1') or parsed.username or parsed.password or parsed.path not in ('','/') or parsed.query or parsed.fragment:raise ValueError('Only localhost citation bridge allowed')
    token=os.environ.get('LIT_CITATION_TOKEN','').strip()
    if len(token)<32:raise ValueError('Set LIT_CITATION_TOKEN in the environment before starting LibreOffice')
    body=None if data is None else json.dumps(data,ensure_ascii=False).encode('utf-8')
    req=urllib.request.Request(base.rstrip('/')+'/v1/'+path,data=body,headers={'Authorization':'Bearer '+token,'Content-Type':'application/json'})
    with urllib.request.build_opener(urllib.request.ProxyHandler({}),NoRedirect()).open(req,timeout=35) as response:return json.loads(response.read(32*1024*1024))

def document():return XSCRIPTCONTEXT.getDocument()  # provided by Writer's Python macro host

def _state_key(props):
    info=props.getPropertySetInfo()
    current=info.hasPropertyByName(KEY)
    previous=info.hasPropertyByName(LEGACY_KEY)
    if current and previous:raise ValueError('Conflicting citation metadata namespaces')
    return LEGACY_KEY if previous else KEY

def state(doc):
    props=doc.getDocumentProperties().getUserDefinedProperties()
    if not props.getPropertySetInfo().hasPropertyByName(_state_key(props)):
        if ordered(doc):raise ValueError('Managed bookmarks exist without citation metadata')
        return {'document_id':uuid.uuid4().hex,'revision':0,'style':'apa','locale':None,'clusters':{}}
    raw=props.getPropertyValue(_state_key(props))
    if not isinstance(raw,str) or len(raw)>16*1024*1024:raise ValueError('Invalid citation state')
    s=json.loads(raw)
    if not isinstance(s,dict) or not isinstance(s.get('document_id'),str) or not s['document_id'] or type(s.get('revision')) is not int or not 0<=s['revision']<2**64-1 or not isinstance(s.get('clusters'),dict):raise ValueError('Invalid citation state')
    return s
def save_state(doc,s):
    props=doc.getDocumentProperties().getUserDefinedProperties();raw=json.dumps(s,ensure_ascii=False,separators=(',',':'))
    if props.getPropertySetInfo().hasPropertyByName(_state_key(props)):props.setPropertyValue(_state_key(props),raw)
    else:props.addProperty(_state_key(props),0,raw)

def ordered(doc):
    bookmarks=doc.getBookmarks();names=[n for n in bookmarks.getElementNames() if n.startswith(PREFIX) or n==BIB]
    return sorted(names,key=cmp_to_key(lambda a,b:-doc.Text.compareRegionStarts(bookmarks.getByName(a).getAnchor(),bookmarks.getByName(b).getAnchor())))

def get_selection(doc):
    sel=doc.getCurrentController().getSelection()
    if hasattr(sel,'getCount'):
        if sel.getCount()!=1:raise ValueError('Select one body text range')
        sel=sel.getByIndex(0)
    return sel

def insertion_order(doc,name,selection):
    names=ordered(doc);bookmarks=doc.getBookmarks();out=[];inserted=False
    if name in names:raise ValueError('Bookmark already present')
    for existing in names:
        anchor=bookmarks.getByName(existing).getAnchor()
        if doc.Text.compareRegionStarts(anchor.getStart(),selection.getEnd())>=0 and doc.Text.compareRegionStarts(selection.getStart(),anchor.getEnd())>=0:
            raise ValueError('Move outside existing linked citation or bibliography before inserting')
        if not inserted and doc.Text.compareRegionStarts(selection.getStart(),anchor.getStart())>0:out.append(name);inserted=True
        out.append(existing)
    if not inserted:out.append(name)
    return out

def place(doc,name,value,selection=None):
    bookmarks=doc.getBookmarks()
    if bookmarks.hasByName(name):raise ValueError('Bookmark already present')
    selection=selection if selection is not None else get_selection(doc)
    for existing in ordered(doc):
        anchor=bookmarks.getByName(existing).getAnchor()
        # Native UNO comparator is positive for an earlier range.
        if doc.Text.compareRegionStarts(anchor.getStart(),selection.getEnd())>=0 and doc.Text.compareRegionStarts(selection.getStart(),anchor.getEnd())>=0:
            raise ValueError('Move outside existing linked citation or bibliography before inserting')
    cursor=doc.Text.createTextCursorByRange(selection)
    cursor.setString(value);end=cursor.getEnd();cursor.gotoRange(end,False)
    if not cursor.goLeft(len(value.encode('utf-16-le'))//2,True):raise ValueError('Unable to create citation range')
    mark=doc.createInstance('com.sun.star.text.Bookmark');mark.Name=name;doc.Text.insertTextContent(cursor,mark,True)
    if not bookmarks.hasByName(name):raise ValueError('Writer did not create linked bookmark')

class InlineCslParser(HTMLParser):
    """Only native CSL inline marks; no executable HTML or remote resources."""
    tags={'i':'italic','b':'bold','u':'underline','sup':'sup','sub':'sub','span':'smallcaps'}
    def __init__(self):
        super().__init__(convert_charrefs=True);self.stack=[];self.runs=[]
    def handle_starttag(self,tag,attrs):
        if tag not in self.tags or len(self.stack)>=16:raise ValueError('Unsupported CSL inline formatting')
        if tag=='span':
            if attrs!=[('style','font-variant:small-caps')]:raise ValueError('Unsupported CSL span style')
        elif attrs:raise ValueError('Unexpected CSL markup attributes')
        if tag in ('sup','sub') and any(x in ('sup','sub') and x!=tag for x in self.stack):raise ValueError('Conflicting CSL vertical alignment')
        self.stack.append(tag)
    def handle_endtag(self,tag):
        if not self.stack or self.stack.pop()!=tag:raise ValueError('Unbalanced CSL markup')
    def handle_startendtag(self,tag,attrs):raise ValueError('Unsupported CSL empty tag')
    def handle_comment(self,data):raise ValueError('Unexpected CSL comment')
    def handle_decl(self,data):raise ValueError('Unexpected CSL declaration')
    def handle_pi(self,data):raise ValueError('Unexpected CSL instruction')
    def handle_data(self,data):
        if not data:return
        marks=frozenset(self.tags[t] for t in self.stack)
        if self.runs and self.runs[-1][1]==marks:self.runs[-1]=(self.runs[-1][0]+data,marks)
        else:self.runs.append((data,marks))
        if len(self.runs)>100000:raise ValueError('CSL inline run limit')

def inline_runs(formatted):
    plain=formatted.get('plain');html=formatted.get('html')
    if not isinstance(plain,str) or len(plain)>16*1024*1024:raise ValueError('Invalid CSL plain text')
    if html is None:return [(plain,frozenset())]
    if not isinstance(html,str) or len(html)>32*1024*1024:raise ValueError('Invalid CSL inline markup')
    parser=InlineCslParser();parser.feed(html);parser.close()
    if parser.stack or ''.join(text for text,_ in parser.runs)!=plain:raise ValueError('CSL formatting does not match plain text')
    return parser.runs or [('',frozenset())]

def formatted_result(result):
    # Validate every rich fragment before making any Writer edit.
    values={PREFIX+x['id']:inline_runs(x['text']) for x in result['clusters']}
    bibliography=[]
    for entry in result['bibliography']:
        if bibliography:bibliography.append(('\n',frozenset()))
        bibliography.extend(inline_runs(entry['text']))
    values[BIB]=bibliography or [('',frozenset())]
    return values

def apply_marks(cursor,marks):
    import uno
    # Explicit normal values clear obsolete CSL emphasis on a later refresh;
    # unrelated font family, color, size, paragraph styles remain unchanged.
    cursor.CharWeight=150.0 if 'bold'in marks else 100.0
    cursor.CharPosture=uno.Enum('com.sun.star.awt.FontSlant','ITALIC' if 'italic'in marks else 'NONE')
    cursor.CharUnderline=1 if 'underline'in marks else 0
    cursor.CharCaseMap=4 if 'smallcaps'in marks else 0
    cursor.CharEscapement=33 if 'sup'in marks else -33 if 'sub'in marks else 0
    cursor.CharEscapementHeight=58 if 'sup'in marks or 'sub'in marks else 100

def move_exact(cursor,text):
    # UNO cursor implementations count UTF-16 units or character positions.
    # Never apply formatting to an approximate range: verify exact text.
    start=cursor.getStart()
    for count in dict.fromkeys([len(text.encode('utf-16-le'))//2,len(text)]):
        cursor.gotoRange(start,False)
        if cursor.goRight(count,True) and cursor.String==text:return
    raise ValueError('Writer could not select the exact CSL text range; no guessed formatting')

def replace_bookmark(doc,name,runs):
    bookmarks=doc.getBookmarks();anchor=bookmarks.getByName(name).getAnchor()
    plain=''.join(text for text,_ in runs)
    anchor.setString(plain)
    if not bookmarks.hasByName(name):raise ValueError('Writer lost a bookmark while updating')
    anchor=bookmarks.getByName(name).getAnchor()
    if anchor.String!=plain:raise ValueError('Writer bookmark range changed unexpectedly')
    cursor=doc.Text.createTextCursorByRange(anchor.getStart())
    for text,marks in runs:
        if not text:continue
        move_exact(cursor,text);apply_marks(cursor,marks);cursor.collapseToEnd()
    if bookmarks.getByName(name).getAnchor().String!=plain:raise ValueError('Writer bookmark changed while formatting')

def refresh_document(doc):
    s=state(doc);names=ordered(doc);bookmarks=doc.getBookmarks()
    props=doc.getDocumentProperties().getUserDefinedProperties();had_state=props.getPropertySetInfo().hasPropertyByName(_state_key(props))
    raw=props.getPropertyValue(_state_key(props)) if had_state else None;body=doc.Text.String
    before=[(name,bookmarks.getByName(name).getAnchor().String) for name in names]
    request=make_request(s,names);result=call('render',request);validate(request,result)
    values=formatted_result(result)
    if props.getPropertySetInfo().hasPropertyByName(_state_key(props))!=had_state or ordered(doc)!=names or doc.Text.String!=body or (had_state and (state(doc)!=s or props.getPropertyValue(_state_key(props))!=raw)) or [(n,bookmarks.getByName(n).getAnchor().String) for n in names]!=before:
        raise ValueError('Document changed during render; retry')
    if not names:return len(result['clusters'])
    # Apply all managed ranges in one named native undo context. On failure
    # rollback only this exact new context, never an earlier user undo item.
    manager=doc.getUndoManager();name='Lit citation refresh '+uuid.uuid4().hex
    manager.enterUndoContext(name)
    try:
        for bookmark in reversed(names):replace_bookmark(doc,bookmark,values[bookmark])
    except BaseException as exc:
        manager.leaveUndoContext()
        try:
            if manager.isUndoPossible() and manager.getCurrentUndoActionTitle()==name:manager.undo()
            if ordered(doc)!=names or doc.Text.String!=body or props.getPropertySetInfo().hasPropertyByName(_state_key(props))!=had_state or (had_state and props.getPropertyValue(_state_key(props))!=raw) or [(n,bookmarks.getByName(n).getAnchor().String) for n in names]!=before:
                raise RuntimeError('Native refresh rollback differs from original')
        except Exception as rollback:
            raise RuntimeError('Citation refresh failed and rollback could not be verified; preserve the document and inspect undo history') from rollback
        raise
    else:
        manager.leaveUndoContext()
    return len(result['clusters'])

def selected_bookmark(doc,selection=None,allow_bibliography=False):
    selection=selection if selection is not None else get_selection(doc)
    bookmarks=doc.getBookmarks();matches=[]
    for name in ordered(doc):
        if name==BIB and not allow_bibliography:continue
        anchor=bookmarks.getByName(name).getAnchor()
        if doc.Text.compareRegionStarts(anchor,selection)>=0 and doc.Text.compareRegionEnds(anchor,selection)<=0:matches.append(name)
    if len(matches)!=1:raise ValueError('Place cursor inside one linked citation'+(' or bibliography' if allow_bibliography else ''))
    return matches[0]

def mutate_existing(doc,before_state,after_state,remove=None,insert=None):
    """Render and validate the complete prospective document before changing
    any native text/range/state. Keep all related text edits in one undo group.
    The original state is explicitly restored on mutation failure because
    document user properties are not guaranteed to be native undo actions.
    """
    names=ordered(doc);bookmarks=doc.getBookmarks()
    before=[(n,bookmarks.getByName(n).getAnchor().String) for n in names]
    make_request(before_state,names) # deny orphaned state even on remove
    props=doc.getDocumentProperties().getUserDefinedProperties();had_state=props.getPropertySetInfo().hasPropertyByName(_state_key(props))
    raw=props.getPropertyValue(_state_key(props)) if had_state else None;body=doc.Text.String
    if had_state and state(doc)!=before_state:raise ValueError('Document changed before render; retry')
    if insert is not None:
        new_name,selection=insert;selected_before=selection.String
        if selected_before:raise ValueError('Place a text cursor without selecting existing document content')
        # Retain a native range, but compare the selected text and boundaries
        # again after the render. This prevents substituting a different user
        # selection or overwriting newly typed text.
        start=doc.Text.createTextCursorByRange(selection.getStart());end=doc.Text.createTextCursorByRange(selection.getEnd())
        wanted=insertion_order(doc,new_name,selection)
    else:wanted=[n for n in names if n!=remove]
    request=make_request(after_state,wanted);result=call('render',request);validate(request,result);values=formatted_result(result)
    if props.getPropertySetInfo().hasPropertyByName(_state_key(props))!=had_state or ordered(doc)!=names or doc.Text.String!=body or (had_state and (state(doc)!=before_state or props.getPropertyValue(_state_key(props))!=raw)) or (not had_state and (names or before_state['clusters'])) or [(n,bookmarks.getByName(n).getAnchor().String) for n in names]!=before:
        raise ValueError('Document changed during render; retry')
    if insert is not None:
        if selection.String!=selected_before or doc.Text.compareRegionStarts(start,selection.getStart())!=0 or doc.Text.compareRegionStarts(end,selection.getEnd())!=0 or insertion_order(doc,new_name,selection)!=wanted:raise ValueError('Insertion selection changed during render; retry')
    manager=doc.getUndoManager();title='Lit citation edit '+uuid.uuid4().hex
    manager.enterUndoContext(title)
    try:
        if insert is not None:
            # Create a managed range only after the whole native render passed.
            # A placeholder allows Writer to create even an empty bibliography
            # range, then the same exact rich formatting path clears it.
            place(doc,new_name,'[Lit citation awaiting refresh]',selection)
            if ordered(doc)!=wanted:raise ValueError('Writer inserted citation at unexpected position')
        # Reverse exact native bookmark ordering avoids positional drift.
        for name in reversed(wanted if insert is not None else names):
            if name==remove:
                mark=bookmarks.getByName(name);anchor=mark.getAnchor();text=anchor.String
                cursor=doc.Text.createTextCursorByRange(anchor)
                if cursor.String!=text:raise ValueError('Managed citation range changed before removal')
                doc.Text.removeTextContent(mark);cursor.setString('')
                if bookmarks.hasByName(name):raise ValueError('Writer did not remove the citation bookmark')
            else:replace_bookmark(doc,name,values[name])
        if ordered(doc)!=wanted:raise ValueError('Writer changed managed bookmarks unexpectedly')
        save_state(doc,after_state)
        if state(doc)!=after_state:raise ValueError('Writer did not commit exact citation state')
    except BaseException as exc:
        manager.leaveUndoContext()
        try:
            if manager.isUndoPossible() and manager.getCurrentUndoActionTitle()==title:manager.undo()
            # Restore original bytes directly; do not call the failed writer
            # or normalize the user's previously persisted JSON representation.
            if had_state:
                if props.getPropertySetInfo().hasPropertyByName(_state_key(props)):props.setPropertyValue(_state_key(props),raw)
                else:props.addProperty(_state_key(props),0,raw)
            elif props.getPropertySetInfo().hasPropertyByName(_state_key(props)):props.removeProperty(_state_key(props))
            if ordered(doc)!=names or doc.Text.String!=body or props.getPropertySetInfo().hasPropertyByName(_state_key(props))!=had_state or (had_state and props.getPropertyValue(_state_key(props))!=raw) or [(n,bookmarks.getByName(n).getAnchor().String) for n in names]!=before:
                raise RuntimeError('Native edit rollback differs from original')
        except Exception as rollback:
            raise RuntimeError('Citation edit failed and rollback could not be verified; preserve the document and inspect undo history') from rollback
        raise
    else:manager.leaveUndoContext()
    return len(result['clusters'])

def citation_affixes(prefix='',suffix=''):
    """Preserve exact plain Unicode affixes, including deliberate spaces.
    Native CSL connector validates and HTML-escapes them on rendering."""
    if any(not isinstance(value,str) or len(value.encode('utf-8'))>1024 or any(ord(c)<32 or 127<=ord(c)<160 for c in value) for value in (prefix,suffix)):
        raise ValueError('Invalid citation affix (maximum 1024 UTF-8 bytes, no control characters)')
    return {'prefix':prefix,'suffix':suffix}

def edit_reference_options(item,locator,label,purpose):
    """Return a new item: no mutation while an owner dialog can cancel."""
    result=copy.deepcopy(item)
    if locator.strip():
        if len(locator.strip().encode('utf-8'))>512 or any(ord(c)<32 for c in locator):raise ValueError('Invalid locator')
        result.update(locator=locator.strip(),label=label.strip() or 'page')
    else:result.pop('locator',None);result.pop('label',None)
    purpose=purpose.strip().lower() or 'normal'
    if purpose not in ('normal','author','year','prose','full'):raise ValueError('Invalid citation purpose')
    if purpose=='normal':result.pop('purpose',None)
    else:result['purpose']=purpose
    return result

def dialog_context(doc):
    """Bind a native modal edit to the exact body/state/managed ranges."""
    props=doc.getDocumentProperties().getUserDefinedProperties()
    raw=props.getPropertyValue(_state_key(props)) if props.getPropertySetInfo().hasPropertyByName(_state_key(props)) else None
    names=ordered(doc);bookmarks=doc.getBookmarks();sel=get_selection(doc)
    return (raw,doc.Text.String,[(n,bookmarks.getByName(n).getAnchor().String) for n in names],
            doc.Text.createTextCursorByRange(sel.getStart()),doc.Text.createTextCursorByRange(sel.getEnd()),sel.String)

def check_dialog_context(doc,before):
    current=dialog_context(doc)
    if current[:3]!=before[:3] or current[5]!=before[5] or doc.Text.compareRegionStarts(current[3],before[3])!=0 or doc.Text.compareRegionStarts(current[4],before[4])!=0:
        raise ValueError('Document or selection changed during citation dialog; retry')

def insert_document(doc,items,selection=None,*,prefix='',suffix=''):
    selection=selection if selection is not None else get_selection(doc)
    before=state(doc);after=copy.deepcopy(before);cid=uuid.uuid4().hex
    if not isinstance(items,list) or not items or len(items)>128:raise ValueError('Select between 1 and 128 references')
    after['clusters'][cid]={'id':cid,'items':copy.deepcopy(items),**citation_affixes(prefix,suffix)};after['revision']+=1
    mutate_existing(doc,before,after,insert=(PREFIX+cid,selection))
    return cid

def bibliography_document(doc,selection=None):
    before=state(doc);after=copy.deepcopy(before);after['revision']+=1
    insert=None if doc.getBookmarks().hasByName(BIB) else (BIB,selection if selection is not None else get_selection(doc))
    return mutate_existing(doc,before,after,insert=insert)

def edit_document(doc,items,selection=None,*,affixes=None):
    name=selected_bookmark(doc,selection);cid=name[len(PREFIX):]
    before=state(doc);after=copy.deepcopy(before)
    if cid not in after['clusters']:raise ValueError('Missing selected citation metadata')
    if not isinstance(items,list) or not items or len(items)>128:raise ValueError('Select between 1 and 128 references')
    after['clusters'][cid]['items']=copy.deepcopy(items)
    if affixes is not None:after['clusters'][cid].update(citation_affixes(**affixes))
    after['revision']+=1
    return mutate_existing(doc,before,after)

def remove_document(doc,selection=None):
    name=selected_bookmark(doc,selection);cid=name[len(PREFIX):]
    before=state(doc);after=copy.deepcopy(before)
    if cid not in after['clusters']:raise ValueError('Missing selected citation metadata')
    del after['clusters'][cid];after['revision']+=1
    return mutate_existing(doc,before,after,remove=name)

def unlink_document(doc,selection=None):
    name=selected_bookmark(doc,selection,allow_bibliography=True)
    bookmarks=doc.getBookmarks();names=ordered(doc)
    s=state(doc);make_request(s,names)
    before=[(n,bookmarks.getByName(n).getAnchor().String) for n in names]
    displayed=dict(before)[name];body=doc.Text.String
    after=copy.deepcopy(s)
    if name.startswith(PREFIX):del after['clusters'][name[len(PREFIX):]]
    after['revision']+=1
    wanted=[n for n in names if n!=name]
    make_request(after,wanted)
    props=doc.getDocumentProperties().getUserDefinedProperties()
    # A managed bookmark requires valid persisted metadata. Preserve its
    # exact original property bytes because Writer custom properties may
    # not participate in the native undo stack.
    raw=props.getPropertyValue(_state_key(props))
    manager=doc.getUndoManager();title='Lit citation unlink '+uuid.uuid4().hex
    manager.enterUndoContext(title)
    try:
        doc.Text.removeTextContent(bookmarks.getByName(name))
        if ordered(doc)!=wanted or doc.Text.String!=body or [(n,bookmarks.getByName(n).getAnchor().String) for n in wanted]!=[(n,t) for n,t in before if n!=name]:
            raise ValueError('Writer changed native text or unrelated bookmarks during unlink')
        save_state(doc,after)
        if state(doc)!=after:raise ValueError('Writer did not commit exact citation state')
    except BaseException as exc:
        manager.leaveUndoContext()
        try:
            if manager.isUndoPossible() and manager.getCurrentUndoActionTitle()==title:manager.undo()
            if props.getPropertySetInfo().hasPropertyByName(_state_key(props)):props.setPropertyValue(_state_key(props),raw)
            else:props.addProperty(_state_key(props),0,raw)
            if ordered(doc)!=names or doc.Text.String!=body or props.getPropertyValue(_state_key(props))!=raw or [(n,bookmarks.getByName(n).getAnchor().String) for n in names]!=before:
                raise RuntimeError('Native unlink rollback differs from original')
        except Exception as rollback:
            raise RuntimeError('Citation unlink failed and rollback could not be verified; preserve the document and inspect undo history') from rollback
        raise
    else:manager.leaveUndoContext()
    try:return {'unlinked':name,'displayed_text':displayed,'updated':refresh_document(doc),'warning':None}
    except Exception as exc:
        # The authorized unlink succeeded. Do not misleadingly imply it failed
        # or reattach it automatically if remaining citation refresh is offline.
        return {'unlinked':name,'displayed_text':displayed,'updated':None,'warning':str(exc)}

def input_dialog(title,label,default=''):
    # Native UNO modal dialog, not a web service or fake prompt.
    ctx=XSCRIPTCONTEXT.getComponentContext();sm=ctx.ServiceManager
    model=sm.createInstanceWithContext('com.sun.star.awt.UnoControlDialogModel',ctx);model.Width=260;model.Height=111;model.Title=title
    text=model.createInstance('com.sun.star.awt.UnoControlFixedTextModel');text.PositionX=7;text.PositionY=5;text.Width=246;text.Height=55;text.Label=label;text.MultiLine=True;model.insertByName('label',text)
    edit=model.createInstance('com.sun.star.awt.UnoControlEditModel');edit.PositionX=7;edit.PositionY=64;edit.Width=246;edit.Height=14;edit.Text=default;model.insertByName('edit',edit)
    for name,x,caption,t in [('ok',134,'OK',1),('cancel',195,'Cancel',2)]:
        b=model.createInstance('com.sun.star.awt.UnoControlButtonModel');b.PositionX=x;b.PositionY=88;b.Width=55;b.Height=14;b.Label=caption;b.PushButtonType=t;model.insertByName(name,b)
    dialog=sm.createInstanceWithContext('com.sun.star.awt.UnoControlDialog',ctx);dialog.setModel(model);toolkit=sm.createInstanceWithContext('com.sun.star.awt.ExtToolkit',ctx);dialog.createPeer(toolkit,None)
    try:return dialog.getControl('edit').getText() if dialog.execute()==1 else None
    finally:dialog.dispose()

def notify(message):
    ctx=XSCRIPTCONTEXT.getComponentContext();toolkit=ctx.ServiceManager.createInstanceWithContext('com.sun.star.awt.Toolkit',ctx);parent=document().getCurrentController().getFrame().getContainerWindow()
    try:
        from com.sun.star.awt.MessageBoxType import INFOBOX
        box=toolkit.createMessageBox(parent,INFOBOX,1,'Lit Citations',str(message));box.execute();box.dispose()
    except Exception:raise RuntimeError(str(message))

def guarded(fn):
    def inner(*args):
        try:fn(document())
        except Exception as exc:notify('Citation command failed: '+str(exc))
    inner.__name__=fn.__name__;return inner

@guarded
def insert_citation(doc):
    before=dialog_context(doc)
    query=input_dialog('Lit Citations','Find a local reference:')
    if query is None:return
    items=call('items?q='+urllib.parse.quote(query))['items'][:12]
    if not items:return notify('No references found')
    listing='\n'.join(f'{i+1}: {x["title"][:45]}' for i,x in enumerate(items))
    chosen=input_dialog('Choose references','Comma-separated reference numbers:\n'+listing,'1')
    if chosen is None:return
    indexes=[int(x.strip())-1 for x in chosen.split(',')];
    if not indexes or any(x<0 or x>=len(items) for x in indexes):raise ValueError('Invalid reference number')
    loc=input_dialog('Citation locator','Page/locator for first reference (optional):','')
    if loc is None:return
    refs=[{'unit_id':items[x]['id']} for x in indexes]
    if loc.strip():refs[0].update({'locator':loc.strip(),'label':'page'})
    prefix=input_dialog('Citation prefix','Text before the complete citation (optional):','')
    if prefix is None:return
    suffix=input_dialog('Citation suffix','Text after the complete citation (optional):','')
    if suffix is None:return
    check_dialog_context(doc,before)
    insert_document(doc,refs,prefix=prefix,suffix=suffix);notify('Citation inserted and bibliography refreshed')

@guarded
def refresh_citations(doc):
    s=state(doc);after=copy.deepcopy(s);after['revision']+=1;notify(f'Updated {mutate_existing(doc,s,after)} citations')

@guarded
def bibliography(doc):
    notify(f'Updated {bibliography_document(doc)} citations and bibliography')

@guarded
def change_style(doc):
    s=state(doc);style=input_dialog('CSL style','Bundled CSL style slug (e.g. apa, ieee, chicago-author-date):',s.get('style','apa'))
    if style is None:return
    after=copy.deepcopy(s);after['style']=style.strip();after['revision']+=1;notify(f'Updated {mutate_existing(doc,s,after)} citations')

@guarded
def unlink_citation(doc):
    result=unlink_document(doc)
    if result['warning']:notify('Unlinked and displayed text retained; remaining citations need refresh: '+result['warning'])
    else:notify(f"Unlinked; updated {result['updated']} remaining citations")

CLUSTER_ACTIONS=('Edit reference','Add reference','Replace reference','Remove reference','Move reference','Affixes','Apply changes')

def _choose_lists(title,lists):
    """Native UNO scrollable list controls; no typed indexes or clipped labels.
    Each entry is its immutable row index, not a title matched back to an ID.
    """
    if not lists or any(not rows or len(rows)>128 for _,rows in lists):raise ValueError('Invalid citation choice list')
    ctx=XSCRIPTCONTEXT.getComponentContext();sm=ctx.ServiceManager
    model=sm.createInstanceWithContext('com.sun.star.awt.UnoControlDialogModel',ctx)
    model.Width=340;model.Height=55+95*len(lists);model.Title=title
    for i,(caption,rows) in enumerate(lists):
        y=5+95*i
        label=model.createInstance('com.sun.star.awt.UnoControlFixedTextModel')
        label.PositionX=7;label.PositionY=y;label.Width=326;label.Height=12;label.Label=caption
        model.insertByName('label'+str(i),label)
        box=model.createInstance('com.sun.star.awt.UnoControlListBoxModel')
        box.PositionX=7;box.PositionY=y+15;box.Width=326;box.Height=75
        box.Dropdown=False;box.MultiSelection=False;box.StringItemList=tuple(rows);box.SelectedItems=(0,)
        model.insertByName('list'+str(i),box)
    y=model.Height-24
    for name,x,caption,t in [('ok',210,'OK',1),('cancel',271,'Cancel',2)]:
        button=model.createInstance('com.sun.star.awt.UnoControlButtonModel')
        button.PositionX=x;button.PositionY=y;button.Width=62;button.Height=16;button.Label=caption;button.PushButtonType=t
        model.insertByName(name,button)
    dialog=sm.createInstanceWithContext('com.sun.star.awt.UnoControlDialog',ctx);dialog.setModel(model)
    toolkit=sm.createInstanceWithContext('com.sun.star.awt.ExtToolkit',ctx);dialog.createPeer(toolkit,None)
    try:
        if dialog.execute()!=1:return None
        selected=tuple(dialog.getControl('list'+str(i)).getSelectedItemPos() for i in range(len(lists)))
        if any(not 0<=at<len(lists[i][1]) for i,at in enumerate(selected)):raise ValueError('Select a citation row and action')
        return selected
    finally:dialog.dispose()

def _reference_title(title):
    # Display only inert one-line text; an unknown identity is never silently
    # replaced by a title match. Existing IDs remain distinct by row position.
    return ' '.join(title.split())[:160] if isinstance(title,str) else ''

def _cluster_labels(items):
    ids=list(dict.fromkeys(x['unit_id'] for x in items))
    result=call('items?'+urllib.parse.urlencode([('id',x) for x in ids]))
    labels={}
    for entry in result['items']:
        id=entry['id']
        if id not in ids or id in labels:raise ValueError('Unexpected reference in exact identity lookup')
        labels[id]=_reference_title(entry.get('title'))
    unavailable=result.get('unavailable',[])
    if len(unavailable)!=len(set(unavailable)) or set(labels).intersection(unavailable) or set(labels).union(unavailable)!=set(ids):raise ValueError('Incomplete exact identity lookup')
    return labels

def _cluster_rows(items,labels):
    rows=[]
    for i,item in enumerate(items):
        id=item['unit_id'];title=labels.get(id) or ('Unavailable reference '+id)
        options=' · '.join(str(x) for x in (item.get('locator'),item.get('label'),item.get('purpose')) if x)
        rows.append(f'{i+1}. {title}'+(' · '+options if options else ''))
    return rows

def _choose_reference():
    query=input_dialog('Find reference','Search local library:')
    if query is None:return None
    hits=call('items?q='+urllib.parse.quote(query))['items'][:100]
    if not hits:notify('No references found');return None
    ids=[x['id'] for x in hits]
    if any(not isinstance(i,str) or not i for i in ids) or len(ids)!=len(set(ids)):raise ValueError('Invalid reference search result')
    picked=_choose_lists('Choose reference',[('Search results',[f'{i+1}. '+(_reference_title(x.get('title')) or x['id']) for i,x in enumerate(hits)])])
    if picked is None:return None
    hit=hits[picked[0]]
    return {'unit_id':hit['id']},_reference_title(hit.get('title'))

def _edit_item_dialog(item):
    locator=input_dialog('Citation locator','Locator (empty clears):',item.get('locator') or '')
    if locator is None:return None
    if locator.strip():
        label=input_dialog('Locator label','CSL label (page, chapter, section, figure, etc.):',item.get('label') or 'page')
        if label is None:return None
    else:label=''
    purpose=input_dialog('Citation purpose','CSL purpose: normal, prose, author, year, full.',item.get('purpose') or 'normal')
    if purpose is None:return None
    return edit_reference_options(item,locator,label,purpose)

def _edit_cluster(doc,cluster,before):
    """An in-memory ordered draft. Only Apply returns a prospective cluster.
    Closing the editor discards every change, even after prior add/reorder.
    """
    items=copy.deepcopy(cluster['items'])
    if not 1<=len(items)<=128:raise ValueError('Select between 1 and 128 references')
    labels=_cluster_labels(items)
    affixes=citation_affixes(cluster.get('prefix') or '',cluster.get('suffix') or '')
    for _ in range(512):
        check_dialog_context(doc,before)
        picked=_choose_lists('Edit citation cluster',[('References in citation order',_cluster_rows(items,labels)),('Action',CLUSTER_ACTIONS)])
        if picked is None:return None
        at,action=picked;check_dialog_context(doc,before)
        if action==6:return items,affixes
        if action==0:
            edited=_edit_item_dialog(items[at])
            if edited is not None:items[at]=edited
        elif action in (1,2):
            if action==1 and len(items)>=128:notify('Maximum 128 references');continue
            new=_choose_reference()
            if new is None:continue
            item,title=new;labels[item['unit_id']]=title
            if action==1:items.insert(at+1,item)
            else:items[at]={**items[at],**item}
        elif action==3:
            if len(items)==1:notify('Keep at least one reference; use Remove citation for the whole cluster');continue
            del items[at]
        elif action==4:
            dest=_choose_lists('Move reference',[('New position',_cluster_rows(items,labels))])
            if dest is not None:items.insert(dest[0],items.pop(at))
        elif action==5:
            prefix=input_dialog('Citation prefix','Text before the complete citation:',affixes['prefix'])
            if prefix is None:continue
            suffix=input_dialog('Citation suffix','Text after the complete citation:',affixes['suffix'])
            if suffix is not None:affixes=citation_affixes(prefix,suffix)
    raise ValueError('Citation edit action limit reached; start again')

@guarded
def edit_citation(doc):
    before=dialog_context(doc);name=selected_bookmark(doc);s=state(doc);cluster=s['clusters'][name[len(PREFIX):]]
    result=_edit_cluster(doc,cluster,before)
    if result is None:return
    items,affixes=result
    # The complete draft remains local; a changed selection/body/state never
    # reaches the native render or transactional publication.
    check_dialog_context(doc,before)
    if selected_bookmark(doc)!=name or state(doc)!=s:raise ValueError('Selected citation changed; reopen the edit dialog')
    notify(f'Updated {edit_document(doc,items,affixes=affixes)} citations and bibliography')

@guarded
def remove_citation(doc):
    name=selected_bookmark(doc);s=state(doc)
    answer=input_dialog('Remove citation','Type REMOVE to delete the managed citation text and refresh remaining citations. Unlink keeps text.','')
    if answer!='REMOVE':return
    if selected_bookmark(doc)!=name or state(doc)!=s:raise ValueError('Selected citation changed; retry')
    notify(f'Removed citation; updated {remove_document(doc)} remaining citations')

g_exportedScripts=(insert_citation,refresh_citations,bibliography,change_style,edit_citation,remove_citation,unlink_citation)
