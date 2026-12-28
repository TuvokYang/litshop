#!/usr/bin/env python3
"""Fail-closed packaging for an exact Windows executable with native UI proof.

Run on the same Windows runner immediately after windows-visible-ui-smoke.py. This
validates consistency and evidence, not an independent attestation of where
the runner executed. The workflow itself must execute on an authorized
native Windows desktop. No untested executable is put in a release ZIP.
"""
import argparse
import hashlib
import json
import re
import runpy
import sys
import struct
import xml.etree.ElementTree as ET
from pathlib import Path, PurePosixPath
import zipfile

STAGES = ("startup", "initial_search", "add", "save", "reopen", "persisted_search")
SHA = re.compile(r"[0-9a-f]{64}")
ARTIFACT_LIMIT = 128 * 1024 * 1024
PNG = b"\x89PNG\r\n\x1a\n"

def require(condition, reason):
    if not condition:
        raise ValueError(reason)

def digest(path):
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()

def proof_member(root, name):
    require(isinstance(name, str) and 0 < len(name) <= 240, "invalid artifact name")
    require("\\" not in name and ":" not in name and "\x00" not in name,
            "unsafe artifact name")
    rel = PurePosixPath(name)
    require(not rel.is_absolute() and rel.parts and all(x not in (".", "..") for x in rel.parts)
            and rel.as_posix() == name, "unsafe artifact path")
    path = root.joinpath(*rel.parts)
    require(path.resolve(strict=True).is_relative_to(root), "artifact escapes evidence root")
    require(not path.is_symlink() and path.is_file(), "artifact must be regular file")
    for parent in path.parents:
        if parent == root:
            break
        require(not parent.is_symlink(), "artifact parent cannot be a symlink")
    require(path.stat().st_size <= ARTIFACT_LIMIT, "artifact too large")
    return path

def verify_proof(exe, cli, evidence):
    root = evidence.parent.resolve(strict=True)
    require(evidence.is_file() and not evidence.is_symlink(), "missing evidence receipt")
    require(evidence.stat().st_size <= 4 * 1024 * 1024, "receipt too large")
    receipt = json.loads(evidence.read_text(encoding="utf-8"))
    require(receipt.get("schema") == 1 and receipt.get("test") == "native-windows-visible-ui-v1",
            "expected native full UI receipt")
    require(receipt.get("passed") is True and receipt.get("platform") == "win32",
            "native Windows basic operations did not pass")
    require(type(receipt.get("interactive_session_id")) is int and receipt["interactive_session_id"] > 0,
            "missing real interactive Windows session")
    windows = receipt.get("windows")
    require(isinstance(windows, list) and len(windows) >= 3 and
            all(type(n) is int for n in windows[:3]) and windows[0] >= 10,
            "missing supported Windows runtime version")
    require(receipt.get("exe_sha256") == digest(exe), "GUI artifact differs from tested PE")
    require(receipt.get("cli_sha256") == digest(cli), "CLI artifact differs from tested PE")
    run_id = receipt.get("run_id")
    require(isinstance(run_id, str) and re.fullmatch(r"[a-zA-Z0-9-]{8,64}", run_id),
            "missing isolated run identifier")
    require(receipt.get("library_name") == "ui-smoke-" + run_id,
            "evidence must use disposable synthetic library")
    synthetic = receipt.get("synthetic")
    require(isinstance(synthetic, dict), "missing synthetic witnesses")
    titles = [synthetic.get(k) for k in ("seed_title", "distractor_title", "added_title")]
    require(all(isinstance(t, str) and 0 < len(t) <= 256 for t in titles) and
            len(set(titles)) == 3, "synthetic titles missing or identical")
    artifacts = receipt.get("artifacts")
    require(isinstance(artifacts, list) and 1 <= len(artifacts) <= 128, "missing bounded artifacts")
    files = {}
    folded = set()
    count = 0
    for a in artifacts:
        require(isinstance(a, dict) and SHA.fullmatch(str(a.get("sha256", ""))),
                "artifact digest missing")
        name = a.get("path")
        path = proof_member(root, name)
        require(name.casefold() not in folded and name.casefold() not in {"ui-smoke.json", "manifest-verification.json"}, "duplicate or reserved artifact filename")
        folded.add(name.casefold())
        count += path.stat().st_size
        require(count <= ARTIFACT_LIMIT, "evidence exceeds packaging budget")
        require(digest(path) == a["sha256"], "evidence artifact digest mismatch: " + name)
        files[name] = path
    stages = receipt.get("stages")
    require(isinstance(stages, list) and all(isinstance(s, dict) for s in stages)
            and tuple(s.get("name") for s in stages) == STAGES, "missing/reordered UI stages")
    used_screens = set()
    for stage in stages:
        require(stage.get("passed") is True and isinstance(stage.get("observations"), dict)
                and stage["observations"], "UI stage not proven: " + stage["name"])
        images = stage.get("screenshots")
        require(isinstance(images, list) and images, "stage missing screenshot: " + stage["name"])
        for img in images:
            require(isinstance(img, dict) and isinstance(img.get("path"), str)
                    and img["path"] in files, "screenshot not recorded as evidence")
            name = img["path"]
            path = files[name]
            require(name not in used_screens, "same screenshot reused across stages")
            used_screens.add(name)
            require(name.lower().endswith(".png") and digest(path) == img.get("sha256"),
                    "screenshot digest/type mismatch")
            with path.open("rb") as f:
                require(f.read(8) == PNG and path.stat().st_size > 64, "invalid PNG evidence")
    observed = {s["name"]: s["observations"] for s in stages}
    seed, other, added = titles
    require(observed["startup"].get("rows") == 2 and
            observed["initial_search"].get("found") == seed and
            observed["initial_search"].get("excluded") == other,
            "initial visible search not proven against both fixture records")
    require(observed["add"].get("entered") == added and
            observed["save"].get("created") == added and
            observed["save"].get("persisted_count") == 3 and
            observed["save"].get("clean_exit") is True,
            "GUI creation and independent durable readback not proven")
    require(observed["reopen"].get("rows") == 3 and
            observed["persisted_search"].get("found") == added and
            observed["persisted_search"].get("excluded") == [seed, other] and
            observed["persisted_search"].get("clean_exit") is True,
            "reopen and persisted GUI search not proven")
    for name in ("startup", "reopen"):
        window = observed[name].get("window")
        require(isinstance(window, dict) and window.get("title") == "litshop · " + receipt["library_name"]
                and window.get("class") == "Zed::Window" and window.get("responsive") is True,
                "real responsive GPUI window not proven")
    require(any(n.lower().endswith(".ocr.json") for n in files), "missing native OCR evidence")
    require(any(n.lower().endswith(".log") for n in files), "missing native runtime logs")
    return receipt, files

def main():
    p = argparse.ArgumentParser()
    p.add_argument("--exe", type=Path, required=True)
    p.add_argument("--cli", type=Path, required=True)
    p.add_argument("--evidence", type=Path, required=True)
    p.add_argument("--out", type=Path, required=True)
    args = p.parse_args()
    if sys.platform != "win32":
        p.error("same native Windows runner required to package a release; Linux cannot release")
    out = args.out.resolve()
    try:
        exe, cli = (x.resolve(strict=True) for x in (args.exe, args.cli))
        evidence = args.evidence.resolve(strict=True)
        require(not out.exists() and out.suffix == ".zip", "output must be a fresh ZIP")
        receipt, files = verify_proof(exe, cli, evidence)
        verifier = runpy.run_path(str(Path(__file__).with_name("verify-windows-manifest.py")))
        manifest = verifier["verify"](exe)
        manifest["cli"] = verifier["verify_cli"](cli)
        require(manifest["pe_sha256"] == receipt["exe_sha256"] and
                manifest["cli"]["pe_sha256"] == receipt["cli_sha256"], "PE witness not exact")
        archive_hashes = {"litshop-gui.exe": receipt["exe_sha256"], "litshop.exe": receipt["cli_sha256"]}
        out.parent.mkdir(parents=True, exist_ok=True)
        temp = out.with_suffix(".partial")
        require(not temp.exists(), "partial archive exists")
        owned_temp = False
        try:
            with zipfile.ZipFile(temp, "x", zipfile.ZIP_DEFLATED, compresslevel=4) as z:
                owned_temp = True
                z.write(exe, "litshop-gui.exe")
                z.write(cli, "litshop.exe")
                z.write(Path(__file__).resolve().parents[1] / "LICENSE", "LICENSE")
                z.write(evidence, "evidence/ui-smoke.json")
                z.writestr("evidence/manifest-verification.json", json.dumps(manifest, indent=2))
                for name, path in sorted(files.items()):
                    z.write(path, "evidence/" + name)
                z.writestr("README-zh-CN.txt",
                          "本构建通过 Windows 原生桌面启动和基础文献操作验收。\n"
                          "具体测试范围、Windows 版本及程序 SHA-256 见 evidence/ui-smoke.json。\n"
                          "基础操作验收不等于全部 V1 功能或性能目标完成。\n")
                z.writestr("SHA256SUMS.txt", "".join(f"{v}  {k}\n" for k,v in archive_hashes.items()))
            with zipfile.ZipFile(temp) as z:
                require(z.testzip() is None, "packaged ZIP CRC failure")
                for name, expected in archive_hashes.items():
                    with z.open(name) as f:
                        require(hashlib.file_digest(f, "sha256").hexdigest() == expected,
                                "packaged program differs from exact tested executable")
                for a in receipt["artifacts"]:
                    with z.open("evidence/" + a["path"]) as f:
                        require(hashlib.file_digest(f, "sha256").hexdigest() == a["sha256"],
                                "packaged evidence differs")
            # Check current executable after packaging; do not publish a modified binary.
            require(digest(exe) == receipt["exe_sha256"] and digest(cli) == receipt["cli_sha256"],
                    "tested program changed while packaging")
            temp.rename(out)
            owned_temp = False
            print(json.dumps({"passed": True, "zip_sha256": digest(out),
                              "exe_sha256": receipt["exe_sha256"], "windows": receipt["windows"]},
                             indent=2))
        finally:
            if owned_temp and temp.exists():
                temp.unlink()
    except (OSError, ValueError, KeyError, TypeError, zipfile.BadZipFile, struct.error, ET.ParseError) as e:
        p.exit(1, f"Windows package BLOCKED: {e}\n")
    return 0

if __name__ == "__main__":
    sys.exit(main())
