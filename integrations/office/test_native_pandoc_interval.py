#!/usr/bin/env python3
"""Actual opted-in independent local citation service with native .lit metadata."""
import argparse, hashlib, json, pathlib, subprocess, tempfile

def run(exe, pandoc):
    exe, pandoc = map(lambda p: str(pathlib.Path(p).resolve(strict=True)), (exe,pandoc))
    with tempfile.TemporaryDirectory(prefix="lit-native-interval-") as t:
        root=pathlib.Path(t); lib=root/"library"
        def cli(*args,expected_failure=False):
            p=subprocess.run([exe,"--library",str(lib),*map(str,args)],text=True,capture_output=True,timeout=80)
            if expected_failure:
                assert p.returncode != 0,p.stdout
                return p.stderr
            assert p.returncode==0,p.stderr
            return p.stdout
        cli("init")
        source=root/"source.json"
        issued={"date-parts":[[2022,11],[2023,2,3]]}
        source.write_text(json.dumps([{"id":"synthetic","type":"article-journal","title":"Independent interval study","author":[{"family":"Doe","given":"Jane"}],"container-title":"Fixture Journal","issued":issued}]),encoding="utf-8")
        before=hashlib.sha256(source.read_bytes()).hexdigest()
        id=json.loads(cli("import-bibliography",source))[0]
        before_unit=json.loads(cli("show",id))
        request={"api_version":1,"document_id":"native-pandoc-fixture","document_revision":4,"style":"apa","locale":"en-US","clusters":[{"id":"c1","items":[{"unit_id":id,"locator":"42","label":"page"}]},{"id":"c2","items":[{"unit_id":id}],"prefix":"see "}]}
        p=root/"request.json";p.write_text(json.dumps(request),encoding="utf-8")
        err=cli("csl-render",p,expected_failure=True)
        assert "cannot render intervals" in err and "panicked" not in err,err
        output=json.loads(cli("csl-render",p,"--pandoc",pandoc))
        assert output["clusters"][0]["text"]["plain"]=="(Doe, 2022–2023, p. 42)", output
        assert output["clusters"][1]["text"]["plain"]=="see (Doe, 2022–2023)", output
        assert output["bibliography"][0]["unit_id"]==id
        assert "2022–2023" in output["bibliography"][0]["text"]["plain"]
        assert "<i>Fixture Journal</i>" in output["bibliography"][0]["text"]["html"]
        assert output["unit_revisions"][id]==before_unit["revision"]
        assert json.loads(cli("show",id))==before_unit
        assert json.loads(cli("export-bibliography","--format","csl-json",id))[0]["issued"]==issued
        assert hashlib.sha256(source.read_bytes()).hexdigest()==before
        cli("csl-render",p,"--pandoc","pandoc",expected_failure=True)
        print("Actual native CLI: native interval guard retained; explicit independent local citeproc produced exact APA interval locator, repeated cluster, italic bibliography, same source/immutable unit, relative executable denied.")
        print("Citation:",output["clusters"][0]["text"]["plain"])
        print("Bibliography:",output["bibliography"][0]["text"]["html"])
        for idx,raw in enumerate(["2022~","2022?","2022%","2022/..","19XX"]):
            bib=root/f"source-{idx}.bib"
            bib.write_text(f"@book{{fixture{idx},title={{Synthetic qualifier {idx}}},date={{{raw}}}}}",encoding="utf-8")
            id2=json.loads(cli("import-bibliography",bib))[0]
            assert json.loads(cli("show",id2))["metadata"]["date"]==raw
            exported=cli("export-bibliography","--format","bibtex",id2)
            assert f"date = {{{raw}}}" in exported and "  year =" not in exported,exported
            roundtrip=root/f"roundtrip-{idx}.bib";roundtrip.write_text(exported,encoding="utf-8")
            id3=json.loads(cli("import-bibliography",roundtrip))[0]
            assert json.loads(cli("show",id3))["metadata"]["date"]==raw
            csl=json.loads(cli("export-bibliography","--format","csl-json",id2))[0]
            if raw=="2022~":
                assert csl["issued"]=={"date-parts":[[2022]],"circa":True}
            else:
                assert csl["issued"]=={"literal":raw},csl
                request["clusters"]=[{"id":"uncertain","items":[{"unit_id":id2}]}]
                p.write_text(json.dumps(request),encoding="utf-8")
                assert "EDTF" in cli("csl-render",p,expected_failure=True)
                assert "EDTF" in cli("csl-render",p,"--pandoc",pandoc,expected_failure=True)
        print("Actual native CLI BibLaTeX exact EDTF qualifier import/export/reimport passed, single-date approximation mapped to CSL circa; unsupported uncertain/open formats protected from silent rendering.")


if __name__=="__main__":
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("executable");p.add_argument("pandoc")
    a=p.parse_args();run(a.executable,a.pandoc)
