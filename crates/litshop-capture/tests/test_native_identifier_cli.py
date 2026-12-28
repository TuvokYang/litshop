#!/usr/bin/env python3
"""Actual native identifier import CLI with explicitly supplied offline provider responses."""
import argparse,hashlib,json,pathlib,subprocess,tempfile
def sha(p):return hashlib.sha256(pathlib.Path(p).read_bytes()).hexdigest()
def run(exe):
    exe=pathlib.Path(exe).resolve(strict=True);before=sha(exe)
    fixture=pathlib.Path(__file__).resolve().parent/"fixtures/identifiers"
    cases=[("doi","10.1234/synthetic-c","crossref","crossref.json"),("doi","10.1234/synthetic-d","datacite","datacite.json"),("isbn","0306406152","open-library","open-library.json"),("pmid","12345678","pubmed","pubmed.xml"),("arxiv","2401.01234","arxiv","arxiv.xml")]
    source_hashes={name:sha(fixture/name) for _,_,_,name in cases}
    with tempfile.TemporaryDirectory(prefix="lit-identifier-cli-") as td:
        root=pathlib.Path(td);lib=root/"library"
        def cli(library,*args,fail=False):
            p=subprocess.run([str(exe),"--library",str(library),*map(str,args)],text=True,capture_output=True,timeout=60)
            if fail:
                assert p.returncode != 0,p.stdout
                return p.stderr
            assert p.returncode==0,p.stderr
            return p.stdout
        cli(lib,"init")
        ids=[];units={}
        for kind,id,provider,name in cases:
            created=json.loads(cli(lib,"resolve-identifier",kind,id,"--provider",provider,"--response",fixture/name))
            assert len(created)==1,created;uid=created[0];ids.append(uid)
            m=json.loads(cli(lib,"show",uid));assert m["metadata"]["extra"]["identifier_response_sha256"]==source_hashes[name]
            cli(lib,"verify",uid);units[provider]=m
        cross=units["crossref"]["metadata"];assert cross["doi"]=="10.1234/synthetic-c";assert cross["url"]=="https://example.invalid/paper?edition=2"
        data=units["datacite"]["metadata"];assert data["publication"]=="Fixture Edited Book" and data["date"]=="2025-02-03"
        book=units["open-library"]["metadata"];assert book["extra"]["ISBN"]=="9780306406157" and book["date"]=="2004-03"
        pubmed=units["pubmed"]["metadata"];assert pubmed["creators"]==["Jane Alice Doe, Jr.","Independent Test Consortium","Q Li"]
        assert pubmed["date"]=="2024-02-29" and pubmed["extra"]["PMID"]=="12345678" and pubmed["extra"]["PMCID"]=="PMC1234567"
        assert "Compound, Named" in pubmed["tags"] and "BACKGROUND:" in pubmed["abstract_text"]
        arxiv=units["arxiv"]["metadata"];assert arxiv["extra"]["arXiv"]=="2401.01234v2" and arxiv["date"]=="2024-01-02"
        assert arxiv["extra"]["arxiv_pdf_proposal"]=="https://arxiv.org/pdf/2401.01234v2"
        # A wrong or ambiguous identity must never create a native unit.
        cli(lib,"resolve-identifier","doi","10.1234/other","--provider","crossref","--response",fixture/"crossref.json",fail=True)
        cli(lib,"resolve-identifier","pmid","12345679","--provider","pubmed","--response",fixture/"pubmed.xml",fail=True)
        cli(lib,"resolve-identifier","arxiv","2401.01234v1","--provider","arxiv","--response",fixture/"arxiv.xml",fail=True)
        evil=root/"malicious.xml";evil.write_text((fixture/"pubmed.xml").read_text().replace("<!DOCTYPE PubmedArticleSet PUBLIC","<!DOCTYPE PubmedArticleSet [<!ENTITY xxe SYSTEM 'file:///private'>] PUBLIC"))
        cli(lib,"resolve-identifier","pmid","12345678","--provider","pubmed","--response",evil,fail=True)
        assert len(cli(lib,"list").splitlines())==5
        refs=json.loads(cli(lib,"export-bibliography","--format","csl-json",*ids));by_id={r["id"]:r for r in refs}
        pm=by_id[units["pubmed"]["id"]];assert pm["author"][0]["suffix"]=="Jr." and pm["author"][1]["literal"]=="Independent Test Consortium"
        ax=by_id[units["arxiv"]["id"]];assert ax["archive"]=="arXiv" and ax["archive_location"]=="2401.01234v2"
        csl=root/"arxiv.json";csl.write_text(json.dumps(ax));other=root/"csl-reimport"
        aid=json.loads(cli(other,"import-bibliography",csl))[0]
        assert json.loads(cli(other,"show",aid))["metadata"]["extra"]["arXiv"]=="2401.01234v2"
        # Every unit is independently recoverable with the provider metadata.
        recovered=root/"recovered"
        for m in units.values():
            uid=m["id"];pack=root/f"{uid}.lit";cli(lib,"export",uid,pack);cli(recovered,"import",pack);cli(recovered,"verify",uid)
            assert json.loads(cli(recovered,"show",uid))["metadata"]==m["metadata"]
        assert len(cli(recovered,"list").splitlines())==5
        assert all(sha(fixture/name)==h for name,h in source_hashes.items())
        assert sha(exe)==before
        print("Actual native CLI offline identifier import: all five independent provider fixtures, exact DOI/PMID/arXiv mismatch denial, NLM external declaration inert/internal entity denial, rich author/date/abstract/identifier metadata, credential-redacted projected URL, versioned arXiv CSL reimport, five independent .lit recovery units exact, source/CLI hashes unchanged. No live provider network in this test.")
if __name__=="__main__":
    p=argparse.ArgumentParser(description=__doc__);p.add_argument("executable");run(p.parse_args().executable)
