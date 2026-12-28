#!/usr/bin/env python3
"""Real CLI migration of multi-type synthetic source in official Zotero11 schema."""
import argparse,hashlib,json,pathlib,subprocess,tempfile

def digest(p):return hashlib.sha256(pathlib.Path(p).read_bytes()).hexdigest()
def run(executable,fixture):
    exe=pathlib.Path(executable).resolve(strict=True);fixture=pathlib.Path(fixture).resolve(strict=True)
    expected=json.loads((fixture/"expected.json").read_text())
    source=fixture/"source";db=source/"zotero.sqlite";assert digest(db)==expected["source_sha256"]
    before=digest(exe)
    with tempfile.TemporaryDirectory(prefix="lit-types-native-") as td:
        root=pathlib.Path(td);lib=root/"library"
        def cli(library,*args,fail=False):
            p=subprocess.run([str(exe),"--library",str(library),*map(str,args)],text=True,capture_output=True,timeout=90)
            if fail:assert p.returncode!=0,p.stdout;return p.stderr
            assert p.returncode==0,p.stderr
            return p.stdout
        report=json.loads(cli(lib,"import-zotero",source));assert report["imported_units"]==len(expected["items"]),report
        ids=[line.split("\t",1)[0] for line in cli(lib,"list").splitlines()]
        assert len(ids)==len(expected["items"])
        refs=json.loads(cli(lib,"export-bibliography","--format","csl-json",*ids));by_id={r["id"]:r for r in refs}
        native={}
        for id in ids:
            m=json.loads(cli(lib,"show",id));md=m["metadata"];meta=json.loads(md["extra"]["zotero_metadata"]);key=json.loads(md["extra"]["zotero_source"])["key"]
            native[key]=(id,m)
            fixture_item=next(row for row in expected["items"] if row["key"]==key)
            assert md["item_type"]==fixture_item["kind"]
            assert all(md["extra"].get(k)==v for k,v in fixture_item["fields"].items()),(fixture_item["kind"],md["extra"],fixture_item["fields"])
            assert [(r["role"],r["given"],r["family"],r["literal_name"]) for r in meta["creators"]]==[tuple(x) for x in fixture_item["creators"]]
            expected_csl=fixture_item["expected_csl"];actual=by_id[id]
            assert all(actual.get(k)==v for k,v in expected_csl.items()),(fixture_item["kind"],expected_csl,actual)
            if fixture_item["kind"] in {"case","statute","patent"}:
                source_date={"case":"dateDecided","patent":"issueDate","statute":"dateEnacted"}[fixture_item["kind"]]
                assert md["date"]==fixture_item["fields"][source_date]
                assert json.loads(md["extra"]["zotero_base_fields"])["date"]==source_date
            if fixture_item["kind"] in {"case","statute","conferencePaper","forumPost","podcast"}:
                assert md["publication"]==expected_csl["container-title"]
            if fixture_item["kind"] in {"thesis","report","dataset","film","computerProgram"}:
                assert md["publication"]==expected_csl["publisher"]
            cli(lib,"verify",id)
        # Exact CSL JSON metadata interchange for standardized fields/roles,
        # including a literal date with numeric prefix that cannot be cited.
        roundtrip=root/"csl.json";roundtrip.write_text(json.dumps(refs),encoding="utf-8")
        csl_lib=root/"csl-reimport";newids=json.loads(cli(csl_lib,"import-bibliography",roundtrip))
        again=json.loads(cli(csl_lib,"export-bibliography","--format","csl-json",*newids))
        wanted={r["title"]:{k:v for k,v in r.items() if k!="id"} for r in refs}
        got={r["title"]:{k:v for k,v in r.items() if k!="id"} for r in again}
        assert wanted==got,[(k,wanted[k],got.get(k)) for k in wanted if wanted[k]!=got.get(k)]
        # Real native rendering over type-specific fields using a controlled
        # original CSL style (no external fetch/copy); prove actual engine sees aliases.
        style='''<style xmlns="http://purl.org/net/xbiblio/csl" version="1.0" class="in-text"><info><title>Fixture type projection</title><id>https://example.org/csl/lit-type</id><updated>2026-01-01T00:00:00+00:00</updated></info><citation><layout delimiter="; "><group delimiter=" | "><text variable="title"/><text variable="authority"/><text variable="number"/><text variable="publisher"/><text variable="container-title"/><date variable="issued"><date-part name="year"/></date></group></layout></citation></style>'''
        chosen=[native[row["key"]][0] for row in expected["items"] if row["kind"] in {"case","patent","thesis","report","conferencePaper"}]
        req=root/"request.json";req.write_text(json.dumps({"api_version":1,"document_id":"types","document_revision":1,"style_xml":style,"clusters":[{"id":"types","items":[{"unit_id":id} for id in chosen]}]}))
        rendered=json.loads(cli(lib,"csl-render",req))["clusters"][0]["text"]["plain"]
        for token in ["Fixture Court","24-A","Fixture Reporter","2024","Fixture Office","TEST123","2023","Fixture University","Fixture Institute","R-22","Fixture Proceedings","Fixture Press"]:
            assert token in rendered,(token,rendered)
        # Uncertainty preserved as literal, not silently changed to exact date by native projection.
        artwork=next(native[r["key"]][0] for r in expected["items"] if r["kind"]=="artwork")
        req.write_text(json.dumps({"api_version":1,"document_id":"uncertain","document_revision":1,"style":"apa","clusters":[{"id":"c1","items":[{"unit_id":artwork}]}]}))
        err=cli(lib,"csl-render",req,fail=True);assert "panicked" not in err
        # Whole-unit .lit recovery exact, including original fields and mapped native dates.
        for row in expected["items"]:
            id,m=native[row["key"]];pack=root/f"{row['key']}.lit";cli(lib,"export",id,pack)
            recovered=root/"recovered";cli(recovered,"import",pack);cli(recovered,"verify",id)
            restored=json.loads(cli(recovered,"show",id));assert restored["metadata"]==m["metadata"]
        repeat=json.loads(cli(lib,"import-zotero",source));assert repeat["imported_units"]==0 and repeat["skipped_units"]==len(ids)
        assert digest(db)==expected["source_sha256"];assert digest(exe)==before
        print(f"Actual native migration {len(ids)} official-schema synthetic bibliographic kinds: exact raw fields and roles, CSL projection, native date/publication aliases, per-unit integrity, real native CSL render, controlled uncertain date rejection, .lit recovery metadata exact, idempotence, source and CLI hashes unchanged")
        print("Actual native type citation:",rendered)
if __name__=="__main__":
    p=argparse.ArgumentParser(description=__doc__);p.add_argument("executable");p.add_argument("fixture");a=p.parse_args();run(a.executable,a.fixture)
