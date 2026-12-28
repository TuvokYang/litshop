#!/usr/bin/env python3
"""Real CLI local dependent CSL parent and tagged metadata transfer fixture."""
import argparse
import json
import pathlib
import subprocess
import tempfile

def run(exe):
    with tempfile.TemporaryDirectory(prefix="lit-dependent-native-") as temp:
        root = pathlib.Path(temp)
        def cli(lib,*args,expect_failure=False):
            p = subprocess.run([exe,"--library",str(lib),*map(str,args)],
                               text=True,capture_output=True,timeout=90)
            if expect_failure:
                assert p.returncode != 0, p.stdout
                return p.stderr
            assert p.returncode == 0,p.stderr
            return p.stdout
        lib = root/"library"
        cli(lib,"init")
        source = root/"fixture.json"
        source.write_text(json.dumps([{
            "type":"patent","title":"Independent portable fixture",
            "author":[{"family":"Doe","given":"Jane","suffix":"Jr.","non-dropping-particle":"van"}],
            "editor":[{"literal":"Research Division"}],
            "issued":{"date-parts":[[2022,11],[2023,2,3]]},
            "container-title":"Fixture Journal","container-title-short":"Fix. J.",
            "collection-title":"Fixture Series","edition":"2","genre":"Technical patent",
            "page":"10-20","version":"1.1","number-of-pages":"20",
            "citation-key":"Fixture2022"
        }]),encoding="utf-8")
        id=json.loads(cli(lib,"import-bibliography",source))[0]
        for fmt,ext in [("ris","ris"),("bibtex","bib"),("endnote","enw")]:
            out=root/f"export.{ext}"
            data=cli(lib,"export-bibliography","--format",fmt,id)
            out.write_text(data,encoding="utf-8")
            if fmt=="ris":assert "SP  - 10" in data and "EP  - 20" in data
            target=root/f"target-{fmt}";cli(target,"init")
            imported=json.loads(cli(target,"import-bibliography",out))[0]
            result=json.loads(cli(target,"export-bibliography","--format","csl-json",imported))[0]
            assert result["type"]=="patent",result
            assert result["author"][0]["suffix"]=="Jr.",result
            assert json.loads(cli(target,"show",imported))["metadata"]["creators"]==["Jane van Doe, Jr."]
            assert result["editor"][0]["literal"]=="Research Division",result
            assert result["edition"]=="2",result
            assert result["collection-title"]=="Fixture Series",result
            assert result["genre"]=="Technical patent",result
            assert result["page"]=="10-20",result
            if fmt in {"ris","bibtex"}: assert result["container-title-short"]=="Fix. J.",result
            if fmt=="bibtex":
                assert result["author"][0]["non-dropping-particle"]=="van",result
                assert result["version"]=="1.1",result
                assert result["number-of-pages"]=="20",result
                assert result["issued"]["date-parts"]==[[2022,11],[2023,2,3]],result
            print(f"Actual CLI {fmt} typed export/reimport passed")
        fixture_dir=pathlib.Path(__file__).resolve().parents[2]/"crates/litshop-citations/tests/fixtures"
        parent=(fixture_dir/"lit-fixture.csl").read_text()
        locale=(fixture_dir/"lit-locale.xml").read_text()
        dependent=lambda href:f'<style xmlns="http://purl.org/net/xbiblio/csl" version="1.0" default-locale="en-US"><info><title>Portable fixture dependent</title><id>https://example.org/csl/adapted</id><link rel="independent-parent" href="{href}"/><updated>2025-01-01T00:00:00+00:00</updated></info></style>'
        req={"api_version":1,"document_id":"dependent-fixture","document_revision":3,"style":"custom",
             "clusters":[{"id":"c1","items":[{"unit_id":id,"locator":"42"}]}],
             "locale_xml":[locale],"style_xml":parent}
        path=root/"citation.json"
        def render(expect_failure=False):
            path.write_text(json.dumps(req),encoding="utf-8")
            return cli(lib,"csl-render",path,expect_failure=expect_failure)
        range_error=render(expect_failure=True)
        assert "cannot render intervals" in range_error and "panicked" not in range_error,range_error
        assert json.loads(cli(lib,"export-bibliography","--format","csl-json",id))[0]["issued"]["date-parts"]==[[2022,11],[2023,2,3]]
        single=json.loads(source.read_text())
        single[0]["issued"]={"date-parts":[[2022,11]]}
        single[0]["citation-key"]="FixtureSingleDate"
        source.write_text(json.dumps(single),encoding="utf-8")
        single_id=json.loads(cli(lib,"import-bibliography",source))[0]
        req["clusters"][0]["items"][0]["unit_id"]=single_id
        print("Actual CLI date interval fails with controlled error and retains exact metadata (no panic)")
        baseline=json.loads(render())
        req["style_xml"]=dependent("https://example.org/csl/lit-fixture")
        render(expect_failure=True)
        req["parent_style_xml"]=parent
        result=json.loads(render())
        assert result["clusters"]==baseline["clusters"]
        assert result["bibliography"]==baseline["bibliography"]
        assert "pg 42" in result["clusters"][0]["text"]["plain"]
        req["style_xml"]=dependent("https://wrong.example/csl/lit-fixture")
        render(expect_failure=True)
        print("Actual CLI dependent local CSL exact parent + locale passed; missing/mismatched parent denied")
if __name__=="__main__":
    p=argparse.ArgumentParser(description=__doc__);p.add_argument("executable");a=p.parse_args();run(str(pathlib.Path(a.executable).resolve()))
