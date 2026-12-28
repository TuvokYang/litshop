#!/usr/bin/env python3
"""Verify explicitly supplied real public provider responses using native CLI.

This is an opt-in interoperability probe, not a fixture downloader. Input names
are fixed to independently selected public bibliographic identifiers (see below).
No response payloads, titles, abstracts or other metadata text are printed.
"""
import argparse
import hashlib
import json
import pathlib
import subprocess
import tempfile

CASES = [
    ("crossref", "crossref", "doi", "10.1038/nature12373", "Crossref"),
    ("datacite", "datacite", "doi", "10.14454/qdd3-ps68", "DataCite"),
    ("pubmed", "pubmed", "pmid", "31452104", "PubMed"),
    ("openlibrary", "open-library", "isbn", "9780306406157", "Open Library"),
    ("arxiv", "arxiv", "arxiv", "1706.03762", "arXiv"),
]


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("executable")
    p.add_argument("response_dir", type=pathlib.Path)
    a = p.parse_args()
    exe = pathlib.Path(a.executable).resolve(strict=True)
    sha = hashlib.sha256(exe.read_bytes()).hexdigest()
    outcomes = []
    with tempfile.TemporaryDirectory(prefix="lit-public-provider-response-") as d:
        for filebase, provider, kind, value, source in CASES:
            path = a.response_dir / (filebase + ".response")
            if not path.is_file():
                outcomes.append({"provider": provider, "id": value, "status": "response unavailable"})
                continue
            before = hashlib.sha256(path.read_bytes()).hexdigest()
            library = pathlib.Path(d) / provider

            def run(*args):
                r = subprocess.run([str(exe), "--library", str(library), *args],
                                   text=True, capture_output=True, timeout=30)
                assert r.returncode == 0, r.stderr
                return r.stdout

            ids = json.loads(run("resolve-identifier", kind, value,
                                 "--provider", provider, "--response", str(path.resolve())))
            assert len(ids) == 1
            uid = ids[0]
            m = json.loads(run("show", uid))["metadata"]
            extra = m["extra"]
            assert extra["identifier_source"] == source
            assert extra["identifier_requested"] == value
            assert extra["identifier_response_sha256"] == before
            if kind == "doi":
                assert m["doi"] == value
            elif kind == "pmid":
                assert extra["PMID"] == value
            elif kind == "isbn":
                assert extra["ISBN"] == value
            else:
                assert extra["arXiv"] == value or extra["arXiv"].startswith(value + "v")
            run("verify", uid)
            assert hashlib.sha256(path.read_bytes()).hexdigest() == before
            outcomes.append({"provider": provider, "id": value, "status": "verified",
                             "response_sha256": before, "authors_count": len(m["creators"]),
                             "abstract_present": bool(m.get("abstract_text")),
                             "native_integrity_verified": True, "source_unchanged": True})
    assert any(x["status"] == "verified" for x in outcomes), "no responses supplied"
    assert hashlib.sha256(exe.read_bytes()).hexdigest() == sha
    print(json.dumps({"cli_sha256": sha, "actual_network_in_this_test": False,
                      "responses": outcomes}, indent=2))


if __name__ == "__main__":
    main()
