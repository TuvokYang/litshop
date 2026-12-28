#!/usr/bin/env python3
"""Prepare own synthetic rich records against a copy of actual Zotero 11 DB.
Only accepts the pinned official-app-created 1000-record synthetic benchmark.
No user data, Zotero code, network, account or original source writes.
Records added by this test are SQL-authored, not user-interface generated.
"""
import argparse
import hashlib
import json
from pathlib import Path
import shutil
import sqlite3
import struct
import zlib

BASE_SHA = "b1d9d23c4064810cc18029b87a3aa9417b375db657cd40ab73cf6782c3768f4d"

def digest(p):
    with p.open("rb") as f:
        return hashlib.file_digest(f,"sha256").hexdigest()

def pdf():
    # Tiny valid one-page original synthetic document, with no embedded annotations.
    stream=b"BT /F1 12 Tf 72 720 Td (Synthetic rich migration fixture) Tj ET"
    objs=[b"<< /Type /Catalog /Pages 2 0 R >>",
          b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
          b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>",
          b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
          b"<< /Length "+str(len(stream)).encode()+b" >>\nstream\n"+stream+b"\nendstream"]
    result=bytearray(b"%PDF-1.4\n")
    offsets=[0]
    for n,obj in enumerate(objs,1):
        offsets.append(len(result)); result+=f"{n} 0 obj\n".encode()+obj+b"\nendobj\n"
    start=len(result)
    result+=f"xref\n0 {len(offsets)}\n0000000000 65535 f \n".encode()
    for off in offsets[1:]: result+=f"{off:010} 00000 n \n".encode()
    result+=f"trailer\n<< /Size {len(offsets)} /Root 1 0 R >>\nstartxref\n{start}\n%%EOF\n".encode()
    return bytes(result)

def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("base",type=Path)
    p.add_argument("destination",type=Path)
    p.add_argument("--linked-images",action="store_true",help="Optional independent rich note fixture with exact and wrong-attachment image link")
    a=p.parse_args()
    if digest(a.base)!=BASE_SHA: raise ValueError("Input is not the pinned synthetic Zotero11 benchmark database")
    a.destination.mkdir(parents=False,exist_ok=False)
    src=a.destination/"source"; src.mkdir()
    db=src/"zotero.sqlite"; shutil.copyfile(a.base,db)
    con=sqlite3.connect(db)
    con.execute("PRAGMA foreign_keys=ON")
    # Retain two real official-app-authored references; the remainder is synthetic.
    con.execute("DELETE FROM items WHERE itemID NOT IN (1,2)")
    assert con.execute("SELECT count(*) FROM items").fetchone()[0]==2
    keys=dict(con.execute("SELECT itemID,key FROM items"))
    local_key=con.execute("SELECT value FROM settings WHERE setting='account' AND key='localUserKey'").fetchone()[0]
    group_id=24680
    wrong_group_id=24681
    con.execute("INSERT INTO libraries(libraryID,type,editable,filesEditable) VALUES(2,'group',1,1)")
    con.execute("INSERT INTO groups(groupID,libraryID,name,description,version) VALUES(?,2,'Synthetic group','Own synthetic test only',0)",(group_id,))
    group_cite=json.dumps({"citationItems":[{"uris":[f"https://zotero.org/groups/{group_id}/items/{keys[2]}"]}]},separators=(",",":"))
    note=(
        f'<div data-schema-version="9"><p>Own synthetic note <a href="zotero://select/library/items/{keys[2]}"><strong><em>related</em></strong></a> '
        '<a href="zotero://open-pdf/library/items/PDF00001?page=1&amp;annotation=ANN00001">exact annotation</a> '
        '<a href="zotero://open-pdf/library/items/PDF00002?page=1&amp;annotation=ANN00001">wrong attachment</a> '
        f"<span data-citation='{group_cite}'><u>group reference</u></span> "
        f'<a href="https://zotero.org/users/local/WRONGLOCAL/items/{keys[2]}">wrong account</a></p>'
        + ('<p><a href="zotero://open-pdf/library/items/PDF00001?page=1&amp;annotation=ANN00001"><img data-attachment-key="IMG00001" alt="Synthetic figure"></a></p>'
           '<p><a href="zotero://open-pdf/library/items/PDF00002?page=1&amp;annotation=ANN00001"><img data-attachment-key="IMG00001" alt="Wrong attachment figure"></a></p></div>'
           if a.linked_images else '<p><img data-attachment-key="IMG00001" alt="Synthetic figure"></p></div>')
    )
    def item(i,kind,key,library=1):
        con.execute("INSERT INTO items(itemID,itemTypeID,libraryID,key) SELECT ?,itemTypeID,?,? FROM itemTypes WHERE typeName=?", (i,library,key,kind))
        assert con.execute("SELECT count(*) FROM items WHERE itemID=?",(i,)).fetchone()[0]==1
    def field(i,name,value):
        con.execute("INSERT OR IGNORE INTO itemDataValues(value) VALUES(?)",(value,))
        con.execute("INSERT INTO itemData(itemID,fieldID,valueID) SELECT ?,f.fieldID,v.valueID FROM fields f JOIN itemDataValues v ON v.value=? WHERE f.fieldName=?",(i,value,name))
    item(1012,"journalArticle",keys[2],library=2)
    field(1012,"title","Same-key synthetic group article")
    def attach(i,key,path,mime,mode,last_read=None):
        item(i,"attachment",key)
        con.execute("INSERT INTO itemAttachments(itemID,parentItemID,linkMode,contentType,path,lastRead) VALUES(?,1,?,?,?,?)",(i,mode,mime,path,last_read))
        field(i,"title",key)
    def add(key,filename,content):
        f=src/"storage"/key/filename; f.parent.mkdir(parents=True,exist_ok=True); f.write_bytes(content); return f
    original=add("PDF00001","original.pdf",pdf())
    attach(1001,"PDF00001","storage:original.pdf","application/pdf",0,1710000000000)
    html=add("HTML0001","index.html", b'<html><head><link rel="stylesheet" href="resources/style.css"></head><body>Own synthetic snapshot</body></html>')
    css=add("HTML0001","resources/style.css",b"body{color:#243748}")
    add("HTML0001",".zotero-ft-cache",b"ignore this non-authoritative cache")
    attach(1002,"HTML0001","storage:index.html","text/html",1)
    attach(1003,"MISSING1","storage:unavailable.pdf","application/pdf",0)
    attach(1004,"LINKURL1",None,"text/html",3)
    field(1004,"url","https://example.invalid/synthetic-link")
    item(1005,"note","NOTE0001")
    con.execute("INSERT INTO itemNotes(itemID,parentItemID,note,title) VALUES(1005,1,?,?)",(note,"Own synthetic note"))
    # Actual tiny RGB PNG with independent synthetic pixel data.
    def chunk(tag,payload):
        return struct.pack(">I",len(payload))+tag+payload+struct.pack(">I",zlib.crc32(tag+payload))
    png=b"\x89PNG\r\n\x1a\n"+chunk(b"IHDR",struct.pack(">IIBBBBB",1,1,8,2,0,0,0))+chunk(b"IDAT",zlib.compress(b"\x00\x42\x84\xc6"))+chunk(b"IEND",b"")
    image=add("IMG00001","figure.png",png)
    item(1011,"attachment","IMG00001")
    con.execute("INSERT INTO itemAttachments(itemID,parentItemID,linkMode,contentType,path) VALUES(1011,1005,4,'image/png','storage:figure.png')")
    item(1006,"note","NOTE0002")
    con.execute("INSERT INTO itemNotes(itemID,parentItemID,note,title) VALUES(1006,NULL,?,?)",("<p>Standalone synthetic note</p>","Standalone synthetic note"))
    for i,key,parent,kind,text,color,pos in (
        (1007,"ANN00001",1001,1,"Synthetic rich migration fixture","#ffd400",{"pageIndex":0,"rects":[[72.0,716.0,259.0,728.0]]}),
        (1008,"ANN00002",1001,5,"migration fixture","#a28ae5",{"pageIndex":0,"rects":[[192.0,716.0,259.0,728.0]]}),
        (1009,"ANN00003",1003,2,None,"#ff6666",{"pageIndex":0,"rects":[[30,30,45,45]]})):
        item(i,"annotation",key)
        con.execute("INSERT INTO itemAnnotations(itemID,parentItemID,type,authorName,text,textNormalized,comment,commentNormalized,color,pageLabel,sortIndex,position,isExternal) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?)",
                    (i,parent,kind,"Synthetic Author",text,text,"Own synthetic comment","Own synthetic comment",color,"1",f"00000|000000|{i:05}",json.dumps(pos),0))
    item(1010,"journalArticle","DELETED1")
    field(1010,"title","Deleted synthetic reference")
    con.execute("INSERT INTO deletedItems(itemID) VALUES(1010)")
    con.execute("INSERT INTO tags(tagID,name) VALUES(1,'Manual Tag'),(2,'Automatic Tag'),(3,'Annotation Tag')")
    con.execute("INSERT INTO itemTags(itemID,tagID,type) VALUES(1,1,0),(1,2,1),(1007,3,0)")
    con.execute("INSERT INTO collections(collectionID,collectionName,parentCollectionID,libraryID,key) VALUES(1,'Research',NULL,1,'COLL0001'),(2,'Methods',1,1,'COLL0002'),(3,'Empty folder',1,1,'COLL0003')")
    con.execute("INSERT INTO collectionItems(collectionID,itemID,orderIndex) VALUES(2,1,0),(1,2,0)")
    con.execute("INSERT INTO relationPredicates(predicateID,predicate) VALUES(1,'dc:relation')")
    con.executemany("INSERT INTO itemRelations(itemID,predicateID,object) VALUES(1,1,?)",
                    [(f"http://zotero.org/users/local/{local_key}/items/{keys[2]}",),(f"http://zotero.org/users/local/{local_key}/items/ANN00001",),
                     (f"http://zotero.org/users/local/{local_key}/items/DELETED1",),
                     (f"https://zotero.org/groups/{group_id}/items/{keys[2]}",),
                     (f"https://zotero.org/groups/{wrong_group_id}/items/{keys[2]}",),
                     (f"https://zotero.org/users/local/WRONGLOCAL/items/{keys[2]}",)])
    con.execute("INSERT INTO itemRelations(itemID,predicateID,object) VALUES(1007,1,?)",(f"https://zotero.org/groups/{group_id}/items/{keys[2]}",))
    con.commit()
    assert con.execute("PRAGMA integrity_check").fetchone()[0]=="ok"
    foreign=con.execute("PRAGMA foreign_key_check").fetchall()
    assert not foreign,foreign[:5]
    con.close()
    files={str(p.relative_to(src)):digest(p) for p in sorted(src.rglob("*")) if p.is_file()}
    (a.destination/"expected.json").write_text(json.dumps({"source_hashes":files,"group_scope_id":group_id,"wrong_group_scope_id":wrong_group_id,"base_sha256":BASE_SHA,"official_root_keys":keys,"note":note,"linked_images":a.linked_images,"pdf_sha256":digest(original),"html_sha256":digest(html),"css_sha256":digest(css),"image_sha256":digest(image),"origin":"SQL-authored rich records in copied official-app database; base references app-authored, no user data"},indent=2))
    assert digest(a.base)==BASE_SHA
    print("Genuine Zotero 11 schema rich fixture: 2 official synthetic parent records + independently authored child and same-key group records, integrity and FK checks ok; base unchanged.")

if __name__=="__main__": main()
