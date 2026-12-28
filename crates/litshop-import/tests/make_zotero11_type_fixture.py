#!/usr/bin/env python3
"""Independent synthetic bibliography records in a copy of the pinned real Zotero11 schema.
No user database, code reuse, network or source mutation."""
import argparse,hashlib,json,pathlib,shutil,sqlite3
BASE_SHA="b1d9d23c4064810cc18029b87a3aa9417b375db657cd40ab73cf6782c3768f4d"
def sha(p):
    return hashlib.sha256(pathlib.Path(p).read_bytes()).hexdigest()
# tuple: kind, fields, source creators (role, given, family, literal), expected portable CSL subset
CASES=[
("case",{"caseName":"Synthetic case","dateDecided":"2024-03-12 March 12, 2024","court":"Fixture Court","docketNumber":"24-A","reporter":"Fixture Reporter","reporterVolume":"7","firstPage":"15","history":"Synthetic history"},[("author","Jane","Judge",False),("counsel","Alex","Counsel",False)],{"type":"legal_case","issued":{"date-parts":[[2024,3,12]]},"authority":"Fixture Court","number":"24-A","container-title":"Fixture Reporter","volume":"7","page":"15","references":"Synthetic history","author":[{"family":"Judge","given":"Jane"}]}),
("patent",{"title":"Synthetic patent","issueDate":"2023-01-05 January 5, 2023","filingDate":"2022-06-00 June 2022","priorityDate":"2021-00-00 2021","patentNumber":"TEST123","issuingAuthority":"Fixture Office","country":"CN","legalStatus":"granted"},[("inventor","Ming","Inventor",False)],{"type":"patent","issued":{"date-parts":[[2023,1,5]]},"submitted":{"date-parts":[[2022,6]]},"original-date":{"date-parts":[[2021]]},"number":"TEST123","authority":"Fixture Office","jurisdiction":"CN","status":"granted","author":[{"family":"Inventor","given":"Ming"}]}),
("statute",{"nameOfAct":"Synthetic Act","dateEnacted":"2020-02-00 February 2020","code":"Fixture Code","publicLawNumber":"L-7","section":"12","pages":"30-35"},[("author","","Fixture Legislature",True)],{"type":"legislation","issued":{"date-parts":[[2020,2]]},"container-title":"Fixture Code","number":"L-7","section":"12","page":"30-35","author":[{"literal":"Fixture Legislature"}]}),
("thesis",{"title":"Synthetic thesis","thesisType":"Doctoral dissertation","university":"Fixture University","place":"Fixture City","date":"2022-00-00 2022","numPages":"123"},[("author","Rui","Student",False)],{"type":"thesis","publisher":"Fixture University","publisher-place":"Fixture City","genre":"Doctoral dissertation","number-of-pages":"123","issued":{"date-parts":[[2022]]}}),
("report",{"title":"Synthetic report","reportNumber":"R-22","reportType":"Technical report","institution":"Fixture Institute","date":"2021-00-00 2021","seriesTitle":"Fixture Reports","seriesNumber":"11"},[("author","","Fixture Institute",True),("seriesEditor","Grace","Series",False),("editor","Eli","Editor",False)],{"type":"report","publisher":"Fixture Institute","genre":"Technical report","number":"R-22","collection-title":"Fixture Reports","collection-number":"11","author":[{"literal":"Fixture Institute"}],"editor":[{"family":"Editor","given":"Eli"}],"collection-editor":[{"family":"Series","given":"Grace"}]}),
("conferencePaper",{"title":"Synthetic proceedings paper","proceedingsTitle":"Fixture Proceedings","conferenceName":"Fixture Meeting","eventPlace":"Fixture City","publisher":"Fixture Press","date":"2025-00-00 2025","pages":"42-48"},[("author","Lin","Researcher",False)],{"type":"paper-conference","container-title":"Fixture Proceedings","publisher":"Fixture Press","event-title":"Fixture Meeting","event-place":"Fixture City","page":"42-48"}),
("dataset",{"title":"Synthetic dataset","identifier":"D-14","versionNumber":"2.1","repository":"Fixture Repository","repositoryLocation":"Fixture Location","format":"CSV","date":"2024-00-00 2024","type":"Research dataset"},[("author","Kai","Data",False)],{"type":"dataset","publisher":"Fixture Repository","publisher-place":"Fixture Location","number":"D-14","version":"2.1","medium":"CSV","genre":"Research dataset"}),
("artwork",{"title":"Synthetic artwork","artworkMedium":"Watercolor","artworkSize":"20 x 30 cm","date":"2020-00-00 circa 2020"},[("artist","Ari","Artist",False)],{"type":"graphic","medium":"Watercolor","dimensions":"20 x 30 cm","author":[{"family":"Artist","given":"Ari"}],"issued":{"literal":"2020-00-00 circa 2020"}}),
("interview",{"title":"Synthetic interview","interviewMedium":"Transcript","date":"2021-04-00 April 2021"},[("interviewee","Ivy","Interviewee",False),("interviewer","Ian","Interviewer",False)],{"type":"interview","medium":"Transcript","author":[{"family":"Interviewee","given":"Ivy"}],"interviewer":[{"family":"Interviewer","given":"Ian"}]}),
("film",{"title":"Synthetic film","distributor":"Fixture Studio","videoRecordingFormat":"DVD","date":"2020-00-00 2020","runningTime":"90 min"},[("director","Dana","Director",False),("producer","Pia","Producer",False),("scriptwriter","Sid","Writer",False),("castMember","Casey","Actor",False)],{"type":"motion_picture","publisher":"Fixture Studio","medium":"DVD","dimensions":"90 min","director":[{"family":"Director","given":"Dana"}],"producer":[{"family":"Producer","given":"Pia"}],"script-writer":[{"family":"Writer","given":"Sid"}],"performer":[{"family":"Actor","given":"Casey"}]}),
("podcast",{"title":"Synthetic podcast","seriesTitle":"Fixture Podcast","episodeNumber":"9","audioFileType":"MP3","date":"2024-00-00 2024"},[("podcaster","Hana","Host",False),("guest","Gus","Guest",False)],{"type":"broadcast","container-title":"Fixture Podcast","number":"9","medium":"MP3","host":[{"family":"Host","given":"Hana"}],"guest":[{"family":"Guest","given":"Gus"}]}),
("standard",{"title":"Synthetic standard","organization":"Fixture Standards Board","number":"STD-1","versionNumber":"3","status":"published","date":"2024-00-00 2024"},[("author","","Fixture Standards Board",True)],{"type":"standard","authority":"Fixture Standards Board","number":"STD-1","version":"3","status":"published","author":[{"literal":"Fixture Standards Board"}]}),
("computerProgram",{"title":"Synthetic software","company":"Fixture Software","versionNumber":"5","date":"2025-00-00 2025"},[("programmer","Pat","Programmer",False)],{"type":"software","publisher":"Fixture Software","version":"5","author":[{"family":"Programmer","given":"Pat"}]}),
("forumPost",{"title":"Synthetic forum post","forumTitle":"Fixture Forum","postType":"Discussion","date":"2025-04-03 April 3, 2025"},[("author","Fay","Author",False)],{"type":"post","container-title":"Fixture Forum","genre":"Discussion","issued":{"date-parts":[[2025,4,3]]}}),
("bill",{"title":"Synthetic bill","billNumber":"B-14","code":"Fixture Bill Code","codePages":"6-8","codeVolume":"2","legislativeBody":"Fixture Assembly","date":"2025-00-00 2025"},[("sponsor","Sam","Sponsor",False),("cosponsor","Co","Sponsor",False)],{"type":"bill","container-title":"Fixture Bill Code","number":"B-14","page":"6-8","volume":"2","authority":"Fixture Assembly","author":[{"family":"Sponsor","given":"Sam"},{"family":"Sponsor","given":"Co"}]}),
("journalArticle",{"title":"Synthetic review","publicationTitle":"Fixture Journal","date":"2024-00-00 2024"},[("author","Rae","Reviewer",False),("reviewedAuthor","Ava","Reviewed",False)],{"type":"article-journal","container-title":"Fixture Journal","author":[{"family":"Reviewer","given":"Rae"}],"reviewed-author":[{"family":"Reviewed","given":"Ava"}]})
]
def main():
    p=argparse.ArgumentParser(description=__doc__);p.add_argument("base",type=pathlib.Path);p.add_argument("destination",type=pathlib.Path);a=p.parse_args()
    assert sha(a.base)==BASE_SHA,"not pinned official synthetic fixture"
    a.destination.mkdir();src=a.destination/"source";src.mkdir();db=src/"zotero.sqlite";shutil.copyfile(a.base,db)
    c=sqlite3.connect(db);c.execute("PRAGMA foreign_keys=ON");c.execute("DELETE FROM items")
    results=[]
    for i,(kind,fields,creators,expected) in enumerate(CASES,1001):
        typ=c.execute("SELECT itemTypeID FROM itemTypes WHERE typeName=?",(kind,)).fetchone()[0]
        key=f"TYPE{i:04d}";c.execute("INSERT INTO items(itemID,itemTypeID,libraryID,key) VALUES(?,?,1,?)",(i,typ,key))
        for k,v in fields.items():
            fid=c.execute("SELECT f.fieldID FROM fields f JOIN itemTypeFields m ON m.fieldID=f.fieldID WHERE m.itemTypeID=? AND f.fieldName=?",(typ,k)).fetchone()
            assert fid,(kind,k)
            c.execute("INSERT OR IGNORE INTO itemDataValues(value) VALUES(?)",(v,))
            c.execute("INSERT INTO itemData(itemID,fieldID,valueID) SELECT ?,?,valueID FROM itemDataValues WHERE value=?",(i,fid[0],v))
        for pos,(role,given,family,literal) in enumerate(creators):
            roleid=c.execute("SELECT c.creatorTypeID FROM creatorTypes c JOIN itemTypeCreatorTypes m USING(creatorTypeID) WHERE m.itemTypeID=? AND c.creatorType=?",(typ,role)).fetchone();assert roleid,(kind,role)
            cid=100000+i*10+pos
            c.execute("INSERT INTO creators(creatorID,firstName,lastName,fieldMode) VALUES(?,?,?,?)",(cid,given,family,int(literal)))
            c.execute("INSERT INTO itemCreators(itemID,creatorID,creatorTypeID,orderIndex) VALUES(?,?,?,?)",(i,cid,roleid[0],pos))
        results.append({"key":key,"kind":kind,"fields":fields,"creators":creators,"expected_csl":expected})
    c.commit();assert c.execute("PRAGMA integrity_check").fetchone()[0]=="ok";assert c.execute("PRAGMA foreign_key_check").fetchall()==[];c.close()
    (a.destination/"expected.json").write_text(json.dumps({"origin":"Independently SQL-authored synthetic types using official Zotero11 schema and valid item fields/creator roles; no user data","base_sha256":BASE_SHA,"source_sha256":sha(db),"items":results},indent=2))
    assert sha(a.base)==BASE_SHA
    print(f"Actual official schema synthetic fixture: {len(results)} item kinds/rows, schema field and role validation + SQLite FK/integrity, source base unchanged")
if __name__=="__main__":main()
