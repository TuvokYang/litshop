#!/usr/bin/env python3
"""Independent QA of Cargo's pinned Windows runtime profile.

This checks selected upstream bytes and generated notice/reference copies.
It is not a license/corresponding-source determination or native-load test.
Ordinary Cargo builds validate their own downloads without this Python tool.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import re
import stat
import sys
from dataclasses import dataclass

SCRIPTS = Path(__file__).resolve().parent


@dataclass(frozen=True)
class RuntimePin:
    key: str
    dll: str
    dll_sha: str
    archive_sha: str
    url: str
    manifest: Path
    count: int

    @property
    def notices(self):
        return f"{self.key}-notices-{self.dll_sha}"

    @property
    def reference(self):
        return f"{self.key}-runtime-reference.txt"


PINS = (
    RuntimePin(
        "pdfium", "pdfium.dll",
        "b9324fe77556753e24443b8ff1d03b39a3aa01ccd6e56e7debb82922438e8965",
        "836a77c9053f624839c66010cddea7b675628a36b8831d2330178bb169d241b6",
        "https://github.com/bblanchon/pdfium-binaries/releases/download/chromium%2F8179/pdfium-win-x64.tgz",
        SCRIPTS / "pdfium-8179-notices.sha256", 21,
    ),
    RuntimePin(
        "mpv", "libmpv-2.dll",
        "94fb87247732c59915cd59808bc582e843a71c22214b7b6c1e5563aa8149cef4",
        "8e5f77430efc53ef175804ba6618527e3af0448a0dcabf04d3cc72659d1a6fce",
        "https://github.com/mpv-player/mpv/releases/download/v0.42.0/libmpv-v0.42.0-x86_64-w64-mingw32-lgpl.zip",
        SCRIPTS / "mpv-0.42.0-lgpl-runtime.sha256", 10,
    ),
)


def require(ok, message):
    if not ok:
        raise ValueError(message)


def parse_manifest(data, count):
    entries = {}
    casefolded = set()
    for line in data.decode("ascii").splitlines():
        match = re.fullmatch(r"([0-9a-f]{64})  ([a-zA-Z0-9._/-]+)", line)
        require(match is not None, "invalid pinned runtime manifest line")
        sha, name = match.groups()
        parts = name.split("/")
        require(all(part not in ("", ".", "..") for part in parts), "unsafe pinned manifest path")
        require(name.casefold() not in casefolded, "duplicate runtime manifest member")
        casefolded.add(name.casefold())
        entries[name] = sha
    require(len(entries) == count, "incomplete pinned runtime manifest")
    return entries


def checked(path, directory=False):
    meta = path.lstat()
    require(not stat.S_ISLNK(meta.st_mode) and
            not (getattr(meta, "st_file_attributes", 0) & 0x400),
            f"runtime path is a link or reparse point: {path}")
    require(stat.S_ISDIR(meta.st_mode) if directory else stat.S_ISREG(meta.st_mode),
            f"invalid runtime path: {path}")
    return path


def member(root, name):
    path = checked(root, directory=True)
    parts = PurePosixPath(name).parts
    for part in parts[:-1]:
        path = checked(path / part, directory=True)
    return checked(path / parts[-1])


def digest(path):
    with path.open("rb") as file:
        return hashlib.file_digest(file, "sha256").hexdigest()


def require_hash(root, name, sha):
    file = member(root, name)
    require(digest(file) == sha, f"runtime digest mismatch: {file}")
    return file


def require_data(root, name, expected):
    path = member(root, name)
    require(path.stat().st_size == len(expected) and path.read_bytes() == expected,
            f"runtime metadata differs: {path}")


def source_record(pin):
    return (
        f"Upstream release URL: {pin.url}\nArchive SHA-256: {pin.archive_sha}\n"
        f"DLL SHA-256: {pin.dll_sha}\n"
        "Pinned local runtime; independently verified required upstream members and complete notice set.\n"
        "Pinned hashes protect reproducibility, not a publisher signature. Retaining these notices is not a complete corresponding-source or redistribution determination.\n"
    ).encode("utf-8")


def reference_record(pin, runtime):
    return (
        f"DLL SHA-256: {pin.dll_sha}\nArchive SHA-256: {pin.archive_sha}\n"
        f"Verified upstream notices: {pin.notices}\n{pin.url}\nRuntime members:\n"
        + "".join(f"{sha}  {name}\n" for name, sha in sorted(runtime.items()))
        + "Local usage only; redistribution requires separate license/corresponding-source review.\n"
    ).encode("utf-8")


def verify_runtime(profile, pin):
    manifest = pin.manifest.read_bytes()
    notices = parse_manifest(manifest, pin.count)
    runtime = {pin.dll: pin.dll_sha}
    if pin.key == "mpv":
        require(notices.pop(pin.dll, None) == pin.dll_sha, "pinned mpv DLL identity differs")
        runtime.update({name: sha for name, sha in notices.items() if name.endswith(".jar")})
    else:
        require(pin.dll not in notices, "unexpected PDFium DLL member")
    for name, sha in runtime.items():
        require_hash(profile, name, sha)
    root = checked(profile / pin.notices, directory=True)
    for name, sha in notices.items():
        require_hash(root, name, sha)
    require_data(root, "SOURCE.txt", source_record(pin))
    require_data(root, "UPSTREAM-SHA256SUMS.txt", manifest)
    require_data(profile, pin.reference, reference_record(pin, runtime))
    # The helper publishes a closed notice directory; detect an extra or
    # substituted file too, including directory links. Do not traverse links.
    found = set()
    for current, folders, files in os.walk(root, followlinks=False):
        current = Path(current)
        for folder in folders:
            checked(current / folder, directory=True)
        for file in files:
            checked(current / file)
            found.add((current / file).relative_to(root).as_posix())
    require(found == set(notices) | {"SOURCE.txt", "UPSTREAM-SHA256SUMS.txt"},
            f"unexpected or missing runtime notice members: {root}")
    # Bind every byte needed by the exact local portable profile. Preserve
    # original upstream notices, including duplicate companion JARs within
    # the notice directory, plus Cargo's generated provenance records.
    package_members = dict(runtime)
    package_members.update({f"{pin.notices}/{name}": sha for name, sha in notices.items()})
    for name, data in ((f"{pin.notices}/SOURCE.txt", source_record(pin)),
                       (f"{pin.notices}/UPSTREAM-SHA256SUMS.txt", manifest),
                       (pin.reference, reference_record(pin, runtime))):
        package_members[name] = hashlib.sha256(data).hexdigest()
    return {"runtime": pin.key, "dll_sha256": pin.dll_sha,
            "archive_sha256": pin.archive_sha, "upstream_url": pin.url,
            "runtime_members": runtime, "notices": pin.notices,
            "notice_file_count": len(found), "package_members": package_members}


def verify_profile(profile, pins=PINS):
    """Both default runtime families, exact member closure (not load/license proof)."""
    profile = checked(profile.absolute(), directory=True)
    require(tuple(pin.key for pin in pins) == ("pdfium", "mpv"),
            "both default Windows runtime families are required")
    results = [verify_runtime(profile, pin) for pin in pins]
    members = {}
    folded = set()
    for result in results:
        for name, sha in result["package_members"].items():
            require(name.casefold() not in folded, "runtime package filename collision")
            folded.add(name.casefold())
            members[name] = sha
    return {"schema": 1, "pinned_runtime_bytes_verified": results,
            "package_members": members, "redistribution_review_required": True,
            "native_pdf_media_load_verified": False}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("profile", type=Path, help="actual executable profile output directory")
    parser.add_argument("--runtime", choices=("pdfium", "mpv"), action="append",
                        help="verify selected default runtime(s); omit to require both")
    args = parser.parse_args()
    try:
        profile = checked(args.profile.absolute(), directory=True)
        if args.runtime:
            report = {"pinned_runtime_bytes_verified": [verify_runtime(profile, pin) for pin in PINS
                      if pin.key in args.runtime], "redistribution_review_required": True,
                      "native_pdf_media_load_verified": False}
        else:
            report = verify_profile(profile)
        print(json.dumps(report, indent=2))
        return 0
    except (ValueError, OSError, UnicodeError) as error:
        print(f"Windows runtime verification failed: {error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
