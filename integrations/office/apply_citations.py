#!/usr/bin/env python3
"""Apply Lit citation-service JSON to a *new* Word DOCX or LibreOffice ODT.

Native persistent Word content controls tagged 'lit:cite:<id>' and
'lit:bibliography' are updated in place within the new document. Native ODT
bookmarks named the same are updated. For simple documents, text markers
{{lit:cite:<id>}} and {{lit:bibliography}} are also supported (one-time use).
Never writes to the input, executes macros, contacts cloud services, or loads
external relationships; ZIP contents outside the targeted document XML are copied.
"""
import argparse
import json
import os
from pathlib import Path
from html.parser import HTMLParser
import re
import tempfile
from xml.dom import minidom, Node
import zipfile
from collections import Counter

W='http://schemas.openxmlformats.org/wordprocessingml/2006/main'
REL='http://schemas.openxmlformats.org/package/2006/relationships'
WORD_REL='http://schemas.openxmlformats.org/officeDocument/2006/relationships/'
O='urn:oasis:names:tc:opendocument:xmlns:text:1.0'
OFFICE='urn:oasis:names:tc:opendocument:xmlns:office:1.0'
STYLE='urn:oasis:names:tc:opendocument:xmlns:style:1.0'
FO='urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0'
XMLNS='http://www.w3.org/2000/xmlns/'
MAX_XML=64*1024*1024
MAX_ARCHIVE=256*1024*1024

class AnchorHits(set):
    """Track identity and multiplicity; strict document updates reject ambiguity."""
    def __init__(self):super().__init__();self.counts=Counter()
    def add(self,value):super().add(value);self.counts[value]+=1
    def update(self,values):
        if isinstance(values,AnchorHits):
            super().update(values);self.counts.update(values.counts)
        else:
            for value in values:self.add(value)

def names(value):
    if value.get('api_version') != 1:
        raise ValueError('Unsupported Lit citation API version')
    result={}
    for c in value['clusters']:
        ident=c['id']
        if not re.fullmatch(r'[a-zA-Z0-9_-]{1,128}',ident):raise ValueError('Invalid citation cluster ID')
        if 'lit:cite:'+ident in result:raise ValueError('Duplicate cluster ID')
        result['lit:cite:'+ident]=c['text']['plain']
    result['lit:bibliography']='\n'.join(b['text']['plain'] for b in value['bibliography'])
    return result

class InlineCslParser(HTMLParser):
    """Parse only the native CSL service's bounded inline markup vocabulary.
    No HTML DOM, links, scripts, CSS URLs, entities/DTDs or external references.
    """
    TAGS={'i':'italic','b':'bold','u':'underline','sup':'sup','sub':'sub','span':'smallcaps'}
    def __init__(self):
        super().__init__(convert_charrefs=True)
        self.stack=[];self.runs=[]
    def handle_starttag(self,tag,attrs):
        if tag not in self.TAGS or len(self.stack)>=16:raise ValueError('Unsupported CSL inline formatting')
        if tag=='span':
            if attrs!=[('style','font-variant:small-caps')]:raise ValueError('Unsupported CSL span style')
        elif attrs:raise ValueError('CSL inline formatting attributes forbidden')
        flag=self.TAGS[tag]
        if flag in ('sup','sub') and any(self.TAGS[t] in ('sup','sub') and t!=tag for t in self.stack):raise ValueError('Conflicting CSL vertical alignment')
        self.stack.append(tag)
    def handle_endtag(self,tag):
        if not self.stack or self.stack[-1]!=tag:raise ValueError('Unbalanced CSL inline formatting')
        self.stack.pop()
    def handle_startendtag(self,tag,attrs):raise ValueError('Unsupported CSL self-closing tag')
    def handle_comment(self,data):raise ValueError('CSL markup comment forbidden')
    def handle_decl(self,decl):raise ValueError('CSL markup declaration forbidden')
    def handle_pi(self,data):raise ValueError('CSL markup instruction forbidden')
    def handle_data(self,data):
        if not data:return
        flags=frozenset(self.TAGS[t] for t in self.stack)
        if self.runs and self.runs[-1][1]==flags:self.runs[-1]=(self.runs[-1][0]+data,flags)
        else:self.runs.append((data,flags))
        if len(self.runs)>100000:raise ValueError('CSL inline run limit')
def inline_runs(formatted):
    plain=formatted['plain'];markup=formatted.get('html')
    if not isinstance(plain,str) or len(plain)>16*1024*1024:raise ValueError('Invalid CSL plain text')
    if markup is None:return [(plain,frozenset())]
    if not isinstance(markup,str) or len(markup)>32*1024*1024:raise ValueError('Invalid CSL inline markup')
    parser=InlineCslParser();parser.feed(markup);parser.close()
    if parser.stack or ''.join(t for t,_ in parser.runs)!=plain:raise ValueError('CSL formatted text does not match plain text')
    return parser.runs or [('',frozenset())]
def rich_names(value):
    result={'lit:cite:'+c['id']:inline_runs(c['text']) for c in value['clusters']}
    bibliography=[]
    for entry in value['bibliography']:
        if bibliography:bibliography.append(('\n',frozenset()))
        bibliography.extend(inline_runs(entry['text']))
    result['lit:bibliography']=bibliography or [('',frozenset())]
    return result
def parse_xml(data):
    if len(data)>MAX_XML:raise ValueError('Document XML exceeds size limit')
    # XML permits UTF-16/32 encodings, whose ASCII declaration bytes contain
    # NULs. Reject declarations before parser/entity expansion in every form.
    declarations=data.replace(b'\0',b'').upper()
    if b'<!DOCTYPE' in declarations or b'<!ENTITY' in declarations:raise ValueError('DTD and entities are rejected')
    return minidom.parseString(data)

def descendants(node,uri,name):return list(node.getElementsByTagNameNS(uri,name))
def parent_tag(node,uri,name):
    p=node.parentNode
    while p is not None:
        if p.nodeType==Node.ELEMENT_NODE and p.namespaceURI==uri and p.localName==name:return p
        p=p.parentNode
    return None

def qname(doc,uri,preferred,local):
    # XML prefixes are syntactic aliases. A valid document may use wml/t
    # rather than w/text, or bind those prefixes to another namespace.
    root=doc.documentElement;prefix=preferred;number=0
    while root.hasAttributeNS(XMLNS,prefix) and root.getAttributeNS(XMLNS,prefix)!=uri:
        number+=1;prefix='lit'+preferred+str(number)
    if not root.hasAttributeNS(XMLNS,prefix):root.setAttributeNS(XMLNS,'xmlns:'+prefix,uri)
    return prefix+':'+local

def set_word_text(el,value):
    # For newlines within a single run, create explicit Word break nodes.
    doc=el.ownerDocument
    for child in list(el.childNodes):el.removeChild(child)
    parts=value.split('\n');el.appendChild(doc.createTextNode(parts[0]));el.setAttribute('xml:space','preserve')
    cursor=el
    for piece in parts[1:]:
        br=doc.createElementNS(W,qname(doc,W,'w','br'));t=doc.createElementNS(W,qname(doc,W,'w','t'));t.setAttribute('xml:space','preserve');t.appendChild(doc.createTextNode(piece));parent=el.parentNode
        parent.insertBefore(br,cursor.nextSibling);parent.insertBefore(t,br.nextSibling);cursor=t

def word_text(el):return ''.join(n.data for n in el.childNodes if n.nodeType in (Node.TEXT_NODE,Node.CDATA_SECTION_NODE))
def set_odt_text(node,value):
    # ODF's text:line-break is preferable to putting a literal newline in a run.
    parts=value.split('\n');node.data=parts[0];cursor=node;doc=node.ownerDocument
    for piece in parts[1:]:
        br=doc.createElementNS(O,qname(doc,O,'text','line-break'));t=doc.createTextNode(piece);node.parentNode.insertBefore(br,cursor.nextSibling);node.parentNode.insertBefore(t,br.nextSibling);cursor=t

def replace_markers(nodes,read,write,plan,found=None):
    # Process from right to left to retain the original text offsets when a
    # marker straddles multiple styled runs. Each underlying marker is replaced
    # once; new generated strings are not interpreted as additional markers.
    if not nodes:return 0
    strings=[read(n) for n in nodes];text=''.join(strings);offsets=[];pos=0
    for s in strings:offsets.append(pos);pos+=len(s)
    matches=[]
    for marker,replacement in plan.items():
        target='{{'+marker+'}}';start=0
        while True:
            i=text.find(target,start)
            if i==-1:break
            matches.append((i,i+len(target),replacement,marker));start=i+len(target)
    for start,end,replacement,marker in sorted(matches,reverse=True):
        first=next(i for i,s in enumerate(strings) if offsets[i]<=start<offsets[i]+len(s))
        last=next(i for i,s in enumerate(strings) if offsets[i]<=end-1<offsets[i]+len(s))
        before=read(nodes[first])[:start-offsets[first]];after=read(nodes[last])[end-offsets[last]:]
        if first==last:write(nodes[first],before+replacement+after)
        else:
            write(nodes[first],before+replacement)
            for i in range(first+1,last):write(nodes[i],'')
            write(nodes[last],after)
        if found is not None:found.add(marker)
    return len(matches)

def word_element(doc,local):return doc.createElementNS(W,qname(doc,W,'w',local))
def simple_word_content(content):
    """Managed simple inline/run or one-paragraph text control only."""
    def elements(node):return [c for c in node.childNodes if c.nodeType==Node.ELEMENT_NODE]
    root=content
    children=elements(root)
    if len(children)==1 and children[0].namespaceURI==W and children[0].localName=='p':root=children[0];children=elements(root)
    old=[n for n in children if n.namespaceURI==W and n.localName=='r']
    if not old or any(n.namespaceURI!=W or n.localName not in ('r','pPr') for n in children):return None
    for run in old:
        if any(n.namespaceURI!=W or n.localName not in ('rPr','t','br','tab') for n in elements(run)):return None
    return root,old
def word_rich_replace(content,sdt,runs):
    """Refuse rich rewriting protected or nested document structures."""
    def elements(node):return [c for c in node.childNodes if c.nodeType==Node.ELEMENT_NODE]
    simple=simple_word_content(content)
    if simple is None:return False
    root,old=simple
    template=next((n for n in elements(old[0]) if n.namespaceURI==W and n.localName=='rPr'),None)
    doc=content.ownerDocument
    controlled={'b','bCs','i','iCs','u','smallCaps','vertAlign'}
    for run in old:root.removeChild(run)
    for text,flags in runs:
        r=word_element(doc,'r')
        props=template.cloneNode(True) if template is not None else word_element(doc,'rPr')
        for n in list(props.childNodes):
            if n.nodeType==Node.ELEMENT_NODE and n.namespaceURI==W and n.localName in controlled:props.removeChild(n)
        for flag,name,val in [('italic','i',None),('bold','b',None),('underline','u','single'),('smallcaps','smallCaps',None),('sup','vertAlign','superscript'),('sub','vertAlign','subscript')]:
            if flag in flags:
                el=word_element(doc,name)
                if val is not None:el.setAttributeNS(W,qname(doc,W,'w','val'),val)
                props.appendChild(el)
        if props.childNodes:r.appendChild(props)
        for i,line in enumerate(text.split('\n')):
            if i:r.appendChild(word_element(doc,'br'))
            t=word_element(doc,'t');t.setAttribute('xml:space','preserve');t.appendChild(doc.createTextNode(line));r.appendChild(t)
        root.appendChild(r)
    return True
def word_note_scopes(doc,kind,ids):
    root=doc.documentElement
    if root.namespaceURI!=W or root.localName!=kind+'s':raise ValueError('Unexpected Word note part root')
    actual={}
    for n in root.childNodes:
        if n.nodeType!=Node.ELEMENT_NODE:continue
        if n.namespaceURI!=W or n.localName!=kind:raise ValueError('Unexpected Word note part element')
        identifier=n.getAttributeNS(W,'id')
        if not re.fullmatch(r'-?[0-9]{1,10}',identifier):raise ValueError('Invalid Word note ID')
        val=int(identifier)
        if val in actual:raise ValueError('Duplicate Word note ID')
        actual[val]=n
    result=[]
    for identifier in sorted(ids):
        n=actual.get(identifier)
        if n is None or n.getAttributeNS(W,'type') not in ('','normal'):raise ValueError('Missing or non-content referenced Word note')
        result.append(n)
    return result

def word_marker_groups(p,controlled):
    """One-time marker text may span ordinary consecutive runs only.
    Do not concatenate text across notes, fields, hyperlinks, drawings,
    controls, tracked changes, or explicit line breaks/tabs.
    """
    group=[]
    for run in p.childNodes:
        if run.nodeType!=Node.ELEMENT_NODE:continue
        if run.namespaceURI==W and run.localName=='r':
            elements=[n for n in run.childNodes if n.nodeType==Node.ELEMENT_NODE]
            texts=[n for n in elements if n.namespaceURI==W and n.localName=='t' and id(n) not in controlled]
            if texts and all(n.namespaceURI==W and n.localName in ('rPr','t') for n in elements):
                group.extend(texts);continue
        if group:yield group;group=[]
    if group:yield group

def update_word(data,plan,rich=None,found=None,note_kind=None,note_ids=None):
    rich=rich or {}
    doc=parse_xml(data);count=0;controlled=set()
    scopes=word_note_scopes(doc,note_kind,note_ids) if note_kind else [doc]
    def scoped(name):return [n for root in scopes for n in descendants(root,W,name)]
    # Exact tags permit later repeated refresh. Require a structurally complete
    # native content control; do not update an unrelated field.
    for sdt in scoped('sdt'):
        props=next((n for n in sdt.childNodes if n.nodeType==Node.ELEMENT_NODE and n.namespaceURI==W and n.localName=='sdtPr'),None)
        tag=descendants(props,W,'tag') if props is not None else []
        if not tag:continue
        key=tag[0].getAttributeNS(W,'val')
        if key not in plan:continue
        contents=[n for n in sdt.childNodes if n.nodeType==Node.ELEMENT_NODE and n.namespaceURI==W and n.localName=='sdtContent']
        if len(contents)!=1:raise ValueError('Malformed tagged Word content control')
        content=contents[0];texts=[t for t in descendants(content,W,'t') if parent_tag(t,W,'sdt') is sdt]
        if not texts:raise ValueError('Tagged Word content control has no editable text run; add placeholder text')
        if simple_word_content(content) is None:raise ValueError('Unsupported protected structure inside managed Word content control')
        for t in texts:controlled.add(id(t))
        # Word plain-text controls cannot legally carry mixed CSL run formats.
        # Rich controls preserve non-CSL run properties such as font and size.
        if key in rich and not descendants(props,W,'text'):
            if word_rich_replace(content,sdt,rich[key]):
                count+=1
                if found is not None:found.add(key)
                continue
            if any(flags for _,flags in rich[key]):raise ValueError('Unsupported structure inside rich Word citation control')
        # Remove old line breaks made by a prior update to avoid accumulating them.
        for br in descendants(content,W,'br'):
            if parent_tag(br,W,'sdt') is sdt:br.parentNode.removeChild(br)
        for tab in descendants(content,W,'tab'):
            if parent_tag(tab,W,'sdt') is sdt:tab.parentNode.removeChild(tab)
        for t in texts[1:]:set_word_text(t,'')
        set_word_text(texts[0],plan[key]);count+=1
        if found is not None:found.add(key)
    # Simple one-time marker fallback, including split Word runs.
    for p in scoped('p'):
        if parent_tag(p,W,'sdt') is None:
            for texts in word_marker_groups(p,controlled):count+=replace_markers(texts,word_text,set_word_text,plan,found)
    return doc.toxml(encoding='utf-8'),count

def odt_marker_groups(p,controlled):
    """Do not interpret a marker crossing a note/field/bookmark/link boundary."""
    group=[]
    def walk(n):
        for child in n.childNodes:
            if child.nodeType==Node.TEXT_NODE and id(child) not in controlled:yield child
            elif child.nodeType==Node.ELEMENT_NODE and child.namespaceURI==O and child.localName=='span':yield from walk(child)
            else:yield None
    for node in walk(p):
        if node is not None:group.append(node)
        elif group:yield group;group=[]
    if group:yield group

class OdtInlineStyles:
    def __init__(self,doc):
        self.doc=doc;self.styles=None;self.cache={}
    def style(self,flags):
        if not flags:return None
        if flags in self.cache:return self.cache[flags]
        root=self.doc.documentElement
        if root.namespaceURI!=OFFICE or root.localName!='document-content':raise ValueError('Rich ODT controls require office:document-content')
        # Unique prefixes ensure correct namespaces without assuming caller's.
        for prefix,uri in [('litstyle',STYLE),('litfo',FO),('litoffice',OFFICE)]:
            old=root.getAttributeNS(XMLNS,prefix)
            if old and old!=uri:raise ValueError('Unexpected ODT Lit namespace collision')
            root.setAttributeNS(XMLNS,'xmlns:'+prefix,uri)
        if self.styles is None:
            self.styles=next((n for n in root.childNodes if n.nodeType==Node.ELEMENT_NODE and n.namespaceURI==OFFICE and n.localName=='automatic-styles'),None)
            if self.styles is None:
                self.styles=self.doc.createElementNS(OFFICE,'litoffice:automatic-styles')
                body=next((n for n in root.childNodes if n.nodeType==Node.ELEMENT_NODE and n.namespaceURI==OFFICE and n.localName=='body'),None)
                if body is None:raise ValueError('ODT office:body missing')
                root.insertBefore(self.styles,body)
        properties={}
        for flag,uri,local,value in [('italic',FO,'font-style','italic'),('bold',FO,'font-weight','bold'),('smallcaps',FO,'font-variant','small-caps'),('underline',STYLE,'text-underline-style','solid'),('sup',STYLE,'text-position','super 58%'),('sub',STYLE,'text-position','sub 58%')]:
            if flag in flags:properties[(uri,local)]=value
        if 'underline' in flags:
            properties[(STYLE,'text-underline-width')]='auto';properties[(STYLE,'text-underline-color')]='font-color'
        key='LitCsl-'+''.join(c for f,c in [('bold','B'),('italic','I'),('smallcaps','C'),('underline','U'),('sup','P'),('sub','S')] if f in flags)
        existing={n.getAttributeNS(STYLE,'name'):n for n in descendants(self.styles,STYLE,'style')}
        name=key;num=1
        while name in existing:
            n=existing[name];ps=descendants(n,STYLE,'text-properties')
            actual={(a.namespaceURI,a.localName):a.value for a in ps[0].attributes.values()} if len(ps)==1 else {}
            if n.getAttributeNS(STYLE,'family')=='text' and actual==properties:self.cache[flags]=name;return name
            num+=1;name=f'{key}-{num}'
        st=self.doc.createElementNS(STYLE,'litstyle:style');st.setAttributeNS(STYLE,'litstyle:name',name);st.setAttributeNS(STYLE,'litstyle:family','text')
        props=self.doc.createElementNS(STYLE,'litstyle:text-properties')
        for (uri,local),value in properties.items():props.setAttributeNS(uri,('litfo:' if uri==FO else 'litstyle:')+local,value)
        st.appendChild(props);self.styles.appendChild(st);self.cache[flags]=name;return name

def odt_rich_insert(doc,parent,before,runs,styles,controlled):
    for text,flags in runs:
        container=parent
        if flags:
            span=doc.createElementNS(O,qname(doc,O,'text','span'));span.setAttributeNS(O,qname(doc,O,'text','style-name'),styles.style(flags));parent.insertBefore(span,before);container=span
        def insert(node):
            if container is parent:container.insertBefore(node,before)
            else:container.appendChild(node)
            if node.nodeType==Node.TEXT_NODE:controlled.add(id(node))
        # Explicit ODF spaces preserve whitespace across styled run boundaries.
        for s in re.split(r'( +|\n|\t)',text):
            if not s:continue
            if s=='\n':insert(doc.createElementNS(O,qname(doc,O,'text','line-break')))
            elif s=='\t':insert(doc.createElementNS(O,qname(doc,O,'text','tab')))
            elif s.startswith(' '):
                sp=doc.createElementNS(O,qname(doc,O,'text','s'))
                if len(s)>1:sp.setAttributeNS(O,qname(doc,O,'text','c'),str(len(s)))
                insert(sp)
            else:insert(doc.createTextNode(s))
def safe_odt_managed_node(node):
    if node.nodeType in (Node.TEXT_NODE,Node.CDATA_SECTION_NODE):return True
    return node.nodeType==Node.ELEMENT_NODE and node.namespaceURI==O and node.localName in ('span','line-break','s','tab') and all(safe_odt_managed_node(c) for c in node.childNodes)

def update_odt(data,plan,rich=None,found=None,note_found=None):
    doc=parse_xml(data);count=0;controlled=set();rich=rich or {};styles=OdtInlineStyles(doc)
    # Writer creates native point bookmarks at collapsed cursor positions.
    # Promote only an exact, unique managed point. A simultaneous point and
    # range (or repeated point) is ambiguous even in otherwise partial mode.
    point_nodes=descendants(doc,O,'bookmark')
    points=Counter(n.getAttributeNS(O,'name') for n in point_nodes)
    starts=Counter(n.getAttributeNS(O,'name') for n in descendants(doc,O,'bookmark-start'))
    ends=Counter(n.getAttributeNS(O,'name') for n in descendants(doc,O,'bookmark-end'))
    for name in points.keys()&plan.keys():
        if points[name]!=1 or starts[name] or ends[name]:raise ValueError('Ambiguous duplicate Lit ODT point bookmark: '+name)
    for point in point_nodes:
        if point.getAttributeNS(O,'name') in plan:
            parent=point.parentNode
            if parent.namespaceURI!=O or parent.localName not in ('p','h') or point.childNodes:
                raise ValueError('Lit ODT point bookmark must be an empty direct paragraph or heading marker')
    for p in descendants(doc,O,'p')+descendants(doc,O,'h'):
        targets=AnchorHits()
        children=list(p.childNodes);active=None;start=None
        for node in children:
            if node.nodeType==Node.ELEMENT_NODE and node.namespaceURI==O and node.localName=='bookmark':
                key=node.getAttributeNS(O,'name')
                if key not in plan:continue
                if active is not None or node.childNodes:raise ValueError('Unsupported nested or nonempty Lit ODT point bookmark')
                # Rename the original marker, retaining native attributes
                # such as xml:id; a matching end is inserted at the same
                # cursor before any prior following text or document fields.
                doc.renameNode(node,O,qname(doc,O,'text','bookmark-start'))
                end=doc.createElementNS(O,qname(doc,O,'text','bookmark-end'))
                end.setAttributeNS(O,qname(doc,O,'text','name'),key)
                p.insertBefore(end,node.nextSibling)
                odt_rich_insert(doc,p,end,rich.get(key,[(plan[key],frozenset())]),styles,controlled)
                count+=1;targets.add(key)
            elif node.nodeType==Node.ELEMENT_NODE and node.namespaceURI==O and node.localName=='bookmark-start':
                key=node.getAttributeNS(O,'name')
                if key in plan and active is None:active=key;start=node
            elif active is not None and node.nodeType==Node.ELEMENT_NODE and node.namespaceURI==O and node.localName=='bookmark-end' and node.getAttributeNS(O,'name')==active:
                # Only bookmarks within the same paragraph are updated; refuse
                # nested protected fields or another bookmark instead of guessing.
                cursor=start.nextSibling;old=[]
                while cursor is not None and cursor is not node:
                    if not safe_odt_managed_node(cursor):raise ValueError('Unsupported structure inside ODT citation bookmark')
                    old.append(cursor);cursor=cursor.nextSibling
                for t in old:p.removeChild(t)
                if active in rich and any(flags for _,flags in rich[active]):
                    odt_rich_insert(doc,p,node,rich[active],styles,controlled)
                else:
                    content=doc.createTextNode('');p.insertBefore(content,node);set_odt_text(content,plan[active])
                    cur=start.nextSibling
                    while cur is not None and cur is not node:
                        if cur.nodeType==Node.TEXT_NODE:controlled.add(id(cur))
                        cur=cur.nextSibling
                count+=1;targets.add(active);active=None;start=None
        if active is not None:raise ValueError('Lit ODT bookmark has no matching end in the paragraph')
        for group in odt_marker_groups(p,controlled):count+=replace_markers(group,lambda n:n.data,set_odt_text,plan,targets)
        if found is not None:found.update(targets)
        if note_found is not None and parent_tag(p,O,'note-body') is not None:note_found.update(targets)
    return doc.toxml(encoding='utf-8'),count

def linked_word_notes(original,main):
    """Resolve only explicitly referenced internal OOXML note parts.

    Note IDs are package identifiers, not visible numbering or CSL note
    positions. Never infer a relationship from a filename or fetch an external
    target. Preserve unreferenced notes (including standard separators).
    """
    document=parse_xml(main)
    refs={}
    for kind in ('footnote','endnote'):
        ids=set()
        for node in descendants(document,W,kind+'Reference'):
            raw=node.getAttributeNS(W,'id')
            if not re.fullmatch(r'[0-9]{1,10}',raw):raise ValueError('Invalid referenced Word note ID')
            ids.add(int(raw))
        if ids:refs[kind]=ids
    if not refs:return {}
    relpart='word/_rels/document.xml.rels'
    if relpart not in original.namelist():raise ValueError('Word note relationship part missing')
    if original.getinfo(relpart).file_size>MAX_XML:raise ValueError('Word note relationship XML exceeds size limit')
    rel=parse_xml(original.read(relpart));root=rel.documentElement
    if root.namespaceURI!=REL or root.localName!='Relationships':raise ValueError('Invalid Word note relationships root')
    result={}
    for kind,ids in refs.items():
        links=[n for n in descendants(root,REL,'Relationship') if n.getAttribute('Type')==WORD_REL+kind+'s']
        if len(links)!=1:raise ValueError('Missing or ambiguous Word note relationship')
        link=links[0]
        if link.getAttribute('TargetMode') not in ('','Internal'):raise ValueError('External Word note target denied')
        target=link.getAttribute('Target')
        # Ordinary package part paths only; no encoded path alias, URI,
        # query, fragment, traversal, or arbitrary package sibling.
        path=target[1:] if target.startswith('/') else 'word/'+target
        if not re.fullmatch(r'word/(?:[a-zA-Z0-9_.-]+/)*[a-zA-Z0-9_.-]+\.xml',path) or any(p in ('.','..','_rels') for p in path.split('/')) or path=='word/document.xml':raise ValueError('Unsafe Word note part target')
        if path not in original.namelist() or path in result:raise ValueError('Missing or shared Word note part')
        result[path]=(kind,ids)
    return result

def apply(input_path,output_path,value,expected_id=None,expected_revision=None,require_all=False):
    source=Path(input_path);dest=Path(output_path)
    if source.resolve()==dest.resolve() or dest.exists():raise ValueError('Output must be a new path; original is never changed')
    if expected_id is not None and value.get('document_id')!=expected_id:raise ValueError('Citation output belongs to a different document')
    if expected_revision is not None and value.get('document_revision')!=expected_revision:raise ValueError('Stale citation output revision')
    extension=source.suffix.lower();plan=names(value);rich=rich_names(value)
    if extension not in ('.docx','.odt') or dest.suffix.lower()!=extension:raise ValueError('Only matching .docx or .odt paths supported')
    entry='word/document.xml' if extension=='.docx' else 'content.xml';fn=update_word if extension=='.docx' else update_odt
    fd,tmp=tempfile.mkstemp(prefix='.lit-office-',dir=dest.parent);os.close(fd)
    try:
        with zipfile.ZipFile(source) as original,zipfile.ZipFile(tmp,'w') as output:
            entries=original.infolist();n=[e.filename for e in entries]
            if len(set(n))!=len(n) or n.count(entry)!=1:raise ValueError('Invalid or ambiguous document archive')
            if sum(e.file_size for e in entries)>MAX_ARCHIVE:raise ValueError('Document exceeds expanded size limit')
            if original.getinfo(entry).file_size>MAX_XML:raise ValueError('XML exceeds size limit')
            count=0;found=AnchorHits();note_found=AnchorHits()
            linked=linked_word_notes(original,original.read(entry)) if extension=='.docx' else {}
            for info in entries:
                if info.filename==entry or info.filename in linked:
                    if info.file_size>MAX_XML:raise ValueError('XML exceeds size limit')
                    raw=original.read(info)
                    if info.filename in linked:
                        kind,ids=linked[info.filename];note_keys=AnchorHits()
                        data,nupdated=update_word(raw,plan,rich,note_keys,kind,ids)
                        found.update(note_keys);note_found.update(note_keys)
                    elif extension=='.docx':data,nupdated=update_word(raw,plan,rich,found)
                    else:data,nupdated=update_odt(raw,plan,rich,found,note_found)
                    count+=nupdated;output.writestr(info,data if nupdated else raw)
                else:output.writestr(info,original.read(info))
            if count==0:raise ValueError('No Lit citation controls or markers found')
            if require_all:
                required={'lit:cite:'+c['id'] for c in value['clusters']}
                if value['bibliography']:required.add('lit:bibliography')
                if required-found:raise ValueError('Missing required Lit citation/bibliography anchors: '+', '.join(sorted(required-found)))
                duplicate={key for key in required if found.counts[key]!=1}
                if duplicate:raise ValueError('Ambiguous duplicate Lit citation/bibliography anchors: '+', '.join(sorted(duplicate)))
                notes={'lit:cite:'+c['id'] for c in value['clusters'] if c.get('note_number') is not None}
                if notes-note_found:raise ValueError('Required note citation anchor is not in a referenced document note: '+', '.join(sorted(notes-note_found)))
        # Exclusive publication, preserving existing destination if racing.
        # The complete archive is staged on the same filesystem, so an atomic
        # hard link works on NTFS/common POSIX filesystems without replacement.
        with open(tmp,'rb') as staged:os.fsync(staged.fileno())
        try:os.link(tmp,dest)
        except FileExistsError:raise
        except OSError:
            created=False
            try:
                with open(dest,'xb') as out,open(tmp,'rb') as src:
                    created=True
                    while data:=src.read(1024*1024):out.write(data)
                    out.flush();os.fsync(out.fileno())
            except BaseException:
                if created:dest.unlink(missing_ok=True)
                raise
        return count
    finally:os.unlink(tmp)

def main():
    parser=argparse.ArgumentParser(description=__doc__);parser.add_argument('input');parser.add_argument('output');parser.add_argument('citation_json');parser.add_argument('--document-id');parser.add_argument('--revision',type=int);parser.add_argument('--require-all',action='store_true',help='Reject missing output anchors and note clusters outside referenced notes');args=parser.parse_args()
    with open(args.citation_json,encoding='utf-8-sig') as stream:value=json.load(stream)
    print(f'Updated {apply(args.input,args.output,value,args.document_id,args.revision,args.require_all)} citation controls/markers; original preserved')
if __name__=='__main__':main()
