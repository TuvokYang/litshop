#!/usr/bin/env python3
"""Review then convert a bounded subset of legacy Zotero DOCX complex fields.
No Zotero execution, network or automatic identity guess. The trusted local
native CLI resolves exact source snapshot URIs and renders CSL. New copies only.
"""
import argparse, hashlib, json, os, re, subprocess, tempfile, zipfile
from pathlib import Path
from xml.dom import Node
from apply_citations import (W, MAX_XML, MAX_ARCHIVE, parse_xml, descendants,
    parent_tag, word_element, qname, simple_word_content, linked_word_notes,
    word_note_scopes, apply)
MAX_FIELD=1024*1024
MAX_ITEMS=10000
MAIN='word/document.xml'

def digest(path):
    h=hashlib.sha256()
    with Path(path).open('rb') as f:
        while chunk:=f.read(1024*1024):h.update(chunk)
    return h.hexdigest()
def unique_object(pairs):
    result={}
    for key,value in pairs:
        if key in result:raise ValueError('Duplicate JSON key in citation instruction')
        result[key]=value
    return result
DECODER=json.JSONDecoder(object_pairs_hook=unique_object,parse_constant=lambda _: (_ for _ in ()).throw(ValueError('Invalid JSON constant')))
def elems(node):return [n for n in node.childNodes if n.nodeType==Node.ELEMENT_NODE]
def isw(node,name):return node.namespaceURI==W and node.localName==name
def text(node):return ''.join(c.data for c in node.childNodes if c.nodeType in (Node.TEXT_NODE,Node.CDATA_SECTION_NODE))
def checked_string(value,limit,label):
    if not isinstance(value,str) or len(value)>limit or any(ord(c)<32 for c in value):raise ValueError('Invalid '+label)
    return value

def parse_instruction(raw):
    if len(raw)>MAX_FIELD:raise ValueError('Citation field exceeds limit')
    raw=raw.strip()
    prefixes={r'^ADDIN\s+ZOTERO_ITEM\s+CSL_CITATION\s+':'citation',r'^ADDIN\s+ZOTERO_BIBL\s+':'bibliography'}
    for prefix,kind in prefixes.items():
        match=re.match(prefix,raw)
        if match:
            rest=raw[match.end():];obj,end=DECODER.raw_decode(rest);tail=rest[end:].strip()
            allowed=('',r'\* MERGEFORMAT') if kind=='citation' else ('CSL_BIBLIOGRAPHY',r'CSL_BIBLIOGRAPHY \* MERGEFORMAT','')
            if tail not in allowed or not isinstance(obj,dict):raise ValueError('Unsupported Zotero field instruction suffix')
            return kind,obj
    raise ValueError('Unsupported Zotero field instruction')

def run_payload(run):
    if not isw(run,'r'):return None
    return [n for n in elems(run) if not isw(n,'rPr')]
def marker(run):
    payload=run_payload(run)
    if payload and len(payload)==1 and isw(payload[0],'fldChar'):return payload[0].getAttributeNS(W,'fldCharType')
    return None

def paragraph_fields(p):
    """Identify complete fields in ordinary paragraph-level runs only. Nested
    or cross-paragraph Zotero fields, protected controls, tracked changes and
    drawings are not rewritten. Unrelated Word fields are left alone."""
    children=elems(p);i=0;result=[]
    while i<len(children):
        if marker(children[i])!='begin':i+=1;continue
        start=i;depth=1;i+=1;separator=None;nested=False;instructions=[]
        while i<len(children) and depth:
            run=children[i];m=marker(run)
            if m=='begin':depth+=1;nested=True
            elif m=='end':depth-=1
            elif m=='separate' and depth==1:
                if separator is not None:raise ValueError('Ambiguous field separators')
                separator=i
            if depth and separator is None:
                instructions.extend(descendants(run,W,'instrText'))
            i+=1
        raw=''.join(text(n) for n in instructions)
        if 'ZOTERO_' not in raw:continue
        if depth or nested or separator is None or any(parent_tag(p,W,tag) is not None for tag in ('sdt','ins','del','moveFrom','moveTo','txbxContent')):raise ValueError('Unsupported incomplete, nested or protected Zotero field')
        instruction_runs=children[start+1:separator]
        for run in instruction_runs:
            payload=run_payload(run)
            if not payload or not all(isw(n,'instrText') for n in payload):raise ValueError('Zotero instruction contains unsupported structure')
        displayed=children[separator+1:i-1]
        if not displayed or any(not run_payload(r) or not all(isw(n,'t') or isw(n,'br') or isw(n,'tab') for n in run_payload(r)) for r in displayed) or not any(descendants(r,W,'t') for r in displayed):raise ValueError('Zotero field display not a simple editable run')
        kind,obj=parse_instruction(raw)
        result.append({'kind':kind,'object':obj,'paragraph':p,'runs':children[start:i],'display':displayed,'instruction_nodes':instructions})
    return result

def scan_archive(source):
    """Read only referenced note scopes; order by native note reference in main
    flow, never infer displayed note numbers from w:id. Refuse concealed legacy
    Zotero fields in unsupported parts/locations."""
    with zipfile.ZipFile(source) as z:
        entries=z.infolist();paths=[e.filename for e in entries]
        if len(paths)!=len(set(paths)) or paths.count(MAIN)!=1 or sum(e.file_size for e in entries)>MAX_ARCHIVE or len(entries)>10000:raise ValueError('Invalid or excessive DOCX archive')
        if any(x.startswith('_xmlsignatures/') or x.endswith('vbaProject.bin') for x in paths):raise ValueError('Signed/macro-enabled document conversion unsupported')
        if z.getinfo(MAIN).file_size>MAX_XML:raise ValueError('Document XML exceeds bound')
        main=z.read(MAIN);linked=linked_word_notes(z,main);docs={MAIN:parse_xml(main)}
        notes={}
        for path,(kind,ids) in linked.items():
            if z.getinfo(path).file_size>MAX_XML:raise ValueError('Note XML exceeds bound')
            docs[path]=parse_xml(z.read(path))
            for n in word_note_scopes(docs[path],kind,ids):notes[(kind,int(n.getAttributeNS(W,'id')))]=(path,n)
        fields=[];seen_notes=set();number=0;consumed=set()
        def scan(root,path,note_number=None):
            nonlocal number
            for p in descendants(root,W,'p'):
                # Ignore nested paragraphs belonging to textboxes etc. If they
                # contain Zotero instructions, the coverage check refuses.
                if parent_tag(p,W,'p') is not None:continue
                f=paragraph_fields(p);by_start={id(x['runs'][0]):x for x in f}
                for run in elems(p):
                    field=by_start.get(id(run))
                    if field:
                        field.update(path=path,note_number=note_number);fields.append(field);consumed.update(id(n) for n in field['instruction_nodes'])
                    for kind in ('footnote','endnote'):
                        for ref in descendants(run,W,kind+'Reference'):
                            if note_number is not None:raise ValueError('Nested Word note reference')
                            key=(kind,int(ref.getAttributeNS(W,'id')))
                            if key in seen_notes or key not in notes:raise ValueError('Duplicate/unavailable Word note reference')
                            seen_notes.add(key);number+=1
                            note_path,n=notes[key];scan(n,note_path,number)
        scan(docs[MAIN],MAIN)
        # Check every instruction, including nested/shared, simple fields,
        # unexpected headers/footers and unsupported/unreferenced note ranges.
        for info in entries:
            if not info.filename.startswith('word/') or not info.filename.endswith('.xml'):continue
            if info.file_size>MAX_XML:raise ValueError('Word XML exceeds bound')
            if info.filename not in docs:
                other=parse_xml(z.read(info))
                if 'ZOTERO_' in ''.join(text(n) for n in descendants(other,W,'instrText')) or any('ZOTERO_' in n.getAttributeNS(W,'instr') for n in descendants(other,W,'fldSimple')):raise ValueError('Zotero fields in unsupported Word part')
                continue
            doc=docs[info.filename]
            unknown=''.join(text(n) for n in descendants(doc,W,'instrText') if id(n) not in consumed)
            if 'ZOTERO_' in unknown or any('ZOTERO_' in n.getAttributeNS(W,'instr') for n in descendants(doc,W,'fldSimple')):raise ValueError('Unrecognized Zotero field location or incomplete field')
            if any(n.getAttributeNS(W,'val').startswith('lit:') for n in descendants(doc,W,'tag')):raise ValueError('Document already has Lit controls; no mixed conversion')
        if not fields or len(fields)>10001:raise ValueError('No supported Zotero fields or field limit exceeded')
        if sum(f['kind']=='bibliography' for f in fields)>1:raise ValueError('Multiple bibliographies not supported')
        return docs,fields

def citation_fields(fields,style,source_sha):
    clusters=[];aliases=[];bibliography=False
    for field in fields:
        obj=field['object']
        if field['kind']=='bibliography':
            if field['note_number'] is not None or set(obj)-{'uncited','omitted','custom'} or any(obj.get(k,[])!=[] for k in ('uncited','omitted','custom')):raise ValueError('Customized, uncited or note bibliography migration unsupported')
            bibliography=True;field['tag']='lit:bibliography';continue
        cid=f'migrated-{len(clusters)+1:05d}';field['tag']='lit:cite:'+cid
        if set(obj)-{'citationID','schema','citationItems','properties'}:raise ValueError('Unsupported citation-level options')
        src=obj.get('citationItems');props=obj.get('properties',{})
        if not isinstance(src,list) or not 1<=len(src)<=128 or not isinstance(props,dict):raise ValueError('Invalid citation item list')
        # Cached formatted/plain output is ignored. Custom edits would be
        # silently lost by CSL re-render and therefore require manual review.
        if props.get('custom') or props.get('unsorted') or props.get('dontUpdate') or any(k not in {'formattedCitation','plainCitation','noteIndex','custom','unsorted','dontUpdate'} for k in props):raise ValueError('Custom/unsorted citation options unsupported')
        cluster={'id':cid,'items':[],'note_number':field['note_number']}
        for item in src:
            if not isinstance(item,dict) or set(item)-{'id','uris','itemData','locator','label','prefix','suffix','suppress-author','author-only'}:raise ValueError('Unsupported Zotero citation item options')
            if item.get('prefix') or item.get('suffix') or item.get('suppress-author') or item.get('author-only'):raise ValueError('Per-item affix/author suppression not exactly representable; no conversion')
            uris=item.get('uris');
            if not isinstance(uris,list) or not 1<=len(uris)<=16:raise ValueError('Citation has no bounded URI identity')
            aliases.append([checked_string(u,4096,'citation URI') for u in uris]);target={}
            if 'locator' in item:
                locator=checked_string(item['locator'],512,'locator')
                if locator.strip():target.update(locator=locator,label=checked_string(item.get('label','page'),64,'locator label'))
                elif locator:raise ValueError('Invalid blank locator')
            elif item.get('label'):raise ValueError('Locator label without locator')
            cluster['items'].append(target)
        clusters.append(cluster)
    if not clusters or len(aliases)>MAX_ITEMS:raise ValueError('No citations or item limit exceeded')
    return {'api_version':1,'document_id':'zotero-docx-'+source_sha,'document_revision':1,'style':checked_string(style,128,'CSL style'),'clusters':clusters},aliases,bibliography

def call_cli(cli,library,args,payload=None):
    # Explicit local executable and library, no shell, no URI arguments or
    # source account data on command line. Bound request/output and time.
    with tempfile.TemporaryDirectory(prefix='lit-manuscript-') as d:
        request=Path(d)/'request.json';out=Path(d)/'out.json'
        if payload is not None:
            data=json.dumps(payload,separators=(',',':'),ensure_ascii=False).encode()
            if len(data)>8*1024*1024:raise ValueError('Native request exceeds bound')
            request.write_bytes(data);args=[*args,str(request)]
        with out.open('wb') as f:
            p=subprocess.run([str(Path(cli).resolve(strict=True)),'--library',str(Path(library).resolve(strict=True)),*args],stdout=f,stderr=subprocess.DEVNULL,timeout=180,check=False)
        if p.returncode or out.stat().st_size>32*1024*1024:raise ValueError('Native citation resolver/render failed or exceeded bound')
        return json.loads(out.read_text('utf-8'),object_pairs_hook=unique_object)

def inspect(source,style,resolve):
    source=Path(source)
    if source.suffix.lower()!='.docx' or source.stat().st_size>MAX_ARCHIVE:raise ValueError('Only bounded DOCX input supported')
    h=digest(source);docs,fields=scan_archive(source)
    request,aliases,bib=citation_fields(fields,style,h)
    mapping=resolve({'api_version':1,'items':aliases})
    if mapping.get('api_version')!=1 or len(mapping.get('items',[]))!=len(aliases):raise ValueError('Invalid native resolver result')
    matched=iter(mapping['items']);issues=[];citations=[]
    for c in request['clusters']:
        review_items=[]
        for i,t in enumerate(c['items']):
            m=next(matched)
            if m.get('status')!='resolved':issues.append({'cluster':c['id'],'item':i+1,'status':m.get('status','unknown')});continue
            u=m['unit'];t['unit_id']=u['unit_id'];review_items.append({'unit_id':u['unit_id'],'revision':u['revision'],'title':u['title']})
        citations.append({'id':c['id'],'note_number':c['note_number'],'units':review_items})
    if digest(source)!=h:raise ValueError('Source DOCX changed during review')
    plan={'api_version':1,'source_docx_sha256':h,'source_db_sha256':mapping['source_sha256'],'source_wal_sha256':mapping.get('source_wal_sha256'),'bibliography_present':bib,'citations':citations,'issues':issues,'request':None if issues else request}
    return plan,docs,fields

def replace_field(field):
    p=field['paragraph'];doc=p.ownerDocument;sdt=word_element(doc,'sdt');props=word_element(doc,'sdtPr');tag=word_element(doc,'tag');tag.setAttributeNS(W,qname(doc,W,'w','val'),field['tag']);props.appendChild(tag);props.appendChild(word_element(doc,'richText'));sdt.appendChild(props)
    body=word_element(doc,'sdtContent')
    for r in field['display']:body.appendChild(r.cloneNode(True))
    if simple_word_content(body) is None:raise ValueError('Unsupported Zotero display field')
    sdt.appendChild(body);p.insertBefore(sdt,field['runs'][0])
    for r in field['runs']:p.removeChild(r)

def convert(source,dest,review,style,resolve,render):
    source=Path(source);dest=Path(dest)
    if dest.suffix.lower()!='.docx' or dest.exists() or dest.resolve()==source.resolve():raise ValueError('Destination must be a new DOCX path')
    plan,docs,fields=inspect(source,style,resolve)
    if plan!=review or plan['issues'] or not plan['request']:raise ValueError('Unresolved/stale reviewed plan; no output')
    # Render actual current native units before writing any document; check
    # exact unit revisions from the reviewed resolver, not just reference IDs.
    output=render(plan['request']);req=plan['request']
    revisions={u['unit_id']:u['revision'] for c in plan['citations'] for u in c['units']}
    if output.get('api_version')!=1 or output.get('document_id')!=req['document_id'] or output.get('document_revision')!=req['document_revision'] or [c['id'] for c in output['clusters']]!=[c['id'] for c in req['clusters']] or output.get('unit_revisions')!=revisions:raise ValueError('Native render no longer matches reviewed units')
    if not plan['bibliography_present']:output={**output,'bibliography':[]}
    for field in fields:replace_field(field)
    changed={f['path'] for f in fields}
    with tempfile.TemporaryDirectory(prefix='lit-zotero-docx-',dir=dest.parent) as d:
        staged=Path(d)/'tagged.docx';result=Path(d)/'rendered.docx'
        with zipfile.ZipFile(source) as z,zipfile.ZipFile(staged,'w') as w:
            for info in z.infolist():w.writestr(info,docs[info.filename].toxml(encoding='utf-8') if info.filename in changed else z.read(info))
        if digest(source)!=plan['source_docx_sha256']:raise ValueError('Original DOCX changed during conversion')
        apply(staged,result,output,req['document_id'],req['document_revision'],require_all=True)
        # No-clobber exclusive final publication; the complete staged archive
        # resides on the destination filesystem. If hard links unavailable,
        # fail closed rather than publish a potentially partial new document.
        with result.open('rb') as f:os.fsync(f.fileno())
        os.link(result,dest)
    return len(fields)

def main():
    p=argparse.ArgumentParser(description=__doc__);p.add_argument('mode',choices=['preview','convert']);p.add_argument('source_docx');p.add_argument('review_json');p.add_argument('--cli',required=True);p.add_argument('--library',required=True);p.add_argument('--zotero-source',required=True);p.add_argument('--style',required=True);p.add_argument('--output');p.add_argument('--confirm-sha256');a=p.parse_args()
    resolve=lambda request:call_cli(a.cli,a.library,['resolve-zotero-citation-uris',str(Path(a.zotero_source).resolve(strict=True))],request)
    render=lambda request:call_cli(a.cli,a.library,['csl-render'],request)
    review=Path(a.review_json)
    if a.mode=='preview':
        plan,_,_=inspect(a.source_docx,a.style,resolve);data=json.dumps(plan,ensure_ascii=False,indent=2,sort_keys=True).encode()
        with review.open('xb') as f:f.write(data)
        print('Review SHA-256:',hashlib.sha256(data).hexdigest(),'unresolved items:',len(plan['issues']))
    else:
        if not a.output or not a.confirm_sha256 or review.stat().st_size>8*1024*1024:raise ValueError('Conversion requires output and exact reviewed SHA-256')
        raw=review.read_bytes()
        if hashlib.sha256(raw).hexdigest()!=a.confirm_sha256:raise ValueError('Review SHA does not match confirmation')
        print('Converted fields:',convert(a.source_docx,a.output,json.loads(raw,object_pairs_hook=unique_object),a.style,resolve,render))
if __name__=='__main__':main()
