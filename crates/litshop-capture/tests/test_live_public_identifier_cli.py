#!/usr/bin/env python3
"""Opt-in real public registry lookup through the compiled native CLI.
Only independent test-selected known public IDs; no user data, no full-text
fetch, credentials or retries. Print identity/source/count evidence only.
"""
import argparse,hashlib,json,pathlib,subprocess,tempfile

def main():
    p=argparse.ArgumentParser(description=__doc__);p.add_argument("executable");p.add_argument("--only",choices=["crossref","datacite","pubmed","open-library","arxiv"]);a=p.parse_args()
    exe=pathlib.Path(a.executable).resolve(strict=True)
    cases=[("crossref","doi","10.1038/nature12373","Crossref"),("datacite","doi","10.14454/qdd3-ps68","DataCite"),("pubmed","pmid","31452104","PubMed"),("open-library","isbn","9780306406157","Open Library"),("arxiv","arxiv","1706.03762","arXiv")]
    results=[]
    print("CLI SHA256:",hashlib.sha256(exe.read_bytes()).hexdigest(),flush=True)
    with tempfile.TemporaryDirectory(prefix="lit-public-identifier-") as folder:
        root=pathlib.Path(folder)
        for name,kind,value,source in cases:
            if a.only and name!=a.only:continue
            lib=root/name
            cmd=[str(exe),"--library",str(lib),"resolve-identifier",kind,value]
            try:
                # DOI fallback can make two bounded 30-second registry calls.
                # Give the native timeouts and one local commit time to finish.
                result=subprocess.run(cmd,text=True,capture_output=True,timeout=70 if name=="datacite" else 40)
            except subprocess.TimeoutExpired:
                results.append({"provider":name,"id":value,"status":"timeout/no result"});print(results[-1],flush=True);continue
            if result.returncode:
                error=result.stderr.lower()
                reason=("TLS/certificate error" if any(x in error for x in ("certificate","unknownissuer","tls")) else
                        "HTTP service rejected/rate-limited" if any(x in error for x in ("403","429","502","503")) else
                        "network timeout" if any(x in error for x in ("timeout","timed out")) else
                        "connection failed" if any(x in error for x in ("connection refused","connect error","connection reset")) else
                        "public registry no result or network unavailable")
                results.append({"provider":name,"id":value,"status":"unverified","reason":reason});print(results[-1],flush=True);continue
            ids=json.loads(result.stdout);assert len(ids)==1,ids
            uid=ids[0]
            def cli(*args):
                q=subprocess.run([str(exe),"--library",str(lib),*args],text=True,capture_output=True,timeout=15)
                assert q.returncode==0,q.stderr
                return q.stdout
            m=json.loads(cli("show",uid));md=m["metadata"];extra=md["extra"]
            assert extra["identifier_source"]==source,(name,extra["identifier_source"])
            assert extra["identifier_requested"]==value
            if kind=="doi": assert md["doi"]==value
            elif kind=="pmid": assert extra["PMID"]==value
            elif kind=="isbn": assert extra["ISBN"]==value
            else: assert extra["arXiv"]==value or extra["arXiv"].startswith(value+"v")
            cli("verify",uid)
            proof={"provider":name,"id":value,"status":"verified","source":source,"response_sha256":extra["identifier_response_sha256"],"authors_count":len(md["creators"]),"abstract_present":bool(md.get("abstract_text")),"native_integrity_verified":True}
            if kind=="arxiv":proof["actual_version"]=extra["arXiv"]
            results.append(proof);print(proof,flush=True)
    print(json.dumps(results,ensure_ascii=False,indent=2),flush=True)
    if any(r["status"]!="verified" for r in results):
        raise SystemExit(2)
if __name__=="__main__":main()
