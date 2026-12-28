#!/usr/bin/env python3
"""Read-only static archive/API audit; does not execute or extract plugin code."""
import argparse
import hashlib
import json
import re
import zipfile
from pathlib import Path

LIMIT_ARCHIVE = 64 * 1024 * 1024
LIMIT_EXPANDED = 128 * 1024 * 1024
LIMIT_MEMBER = 32 * 1024 * 1024
LIMIT_ENTRIES = 4096

# Signals of unsupported Gecko/Zotero host dependencies. Matches are lexical,
# including comments/bundled dead code; never a runtime-compatibility decision.
PATTERNS = {
    "gecko_ChromeUtils": r"\bChromeUtils\s*\.",
    "gecko_Components": r"\bComponents\s*\.",
    "gecko_Services": r"\bServices\s*\.",
    "gecko_XPCOM": r"\b(?:Cc|Ci|Cu|Cr)\s*\.",
    "zotero_SQL": r"\bZotero\s*\.\s*DB\s*\.",
    "zotero_File": r"\bZotero\s*\.\s*File\s*\.",
    "zotero_HTTP": r"\bZotero\s*\.\s*HTTP\s*\.",
    "zotero_Reader": r"\bZotero\s*\.\s*Reader\s*\.",
    "zotero_Notes": r"\bZotero\s*\.\s*Notes\s*\.",
    "zotero_Tabs": r"\bZotero_Tabs\b",
    "dom_window": r"\b(?:window|document)\s*\.",
    "privileged_uri": r"(?:chrome|resource)://",
    "loader": r"\b(?:importESModule|loadSubScript|require)\s*\(",
    "core_Items": r"\bZotero\s*\.\s*Items\s*\.",
    "core_Notifier": r"\bZotero\s*\.\s*Notifier\s*\.",
    "core_Prefs": r"\bZotero\s*\.\s*Prefs\s*\.",
}
PATTERNS = {k: re.compile(v) for k, v in PATTERNS.items()}


def inspect(path):
    size = path.stat().st_size
    if size > LIMIT_ARCHIVE:
        raise ValueError("archive exceeds host budget")
    with path.open("rb") as file:
        digest = hashlib.file_digest(file, "sha256").hexdigest()
    with zipfile.ZipFile(path) as z:
        members = z.infolist()
        expanded = sum(i.file_size for i in members)
        largest = max((i.file_size for i in members), default=0)
        host_budget_ok = bool(members) and len(members) <= LIMIT_ENTRIES and expanded <= LIMIT_EXPANDED and largest <= LIMIT_MEMBER
        # Inspection permits a larger aggregate budget than executable registry;
        # never extract and still bound every individual compressed member.
        if not members or len(members) > LIMIT_ENTRIES or expanded > 256 * 1024 * 1024 or largest > 64 * 1024 * 1024:
            raise ValueError("expanded archive exceeds static audit budget")
        m = z.getinfo("manifest.json")
        if m.file_size > 1024 * 1024:
            raise ValueError("manifest exceeds host budget")
        manifest = json.loads(z.read(m))
        zotero = (manifest.get("applications") or {}).get("zotero") or (manifest.get("browser_specific_settings") or {}).get("zotero") or {}
        features = {k: 0 for k in PATTERNS}
        api_names = set()
        api_re = re.compile(r"\b(?:Zotero\s*\.\s*(?:DB|File|HTTP|Reader|Notes|Items|Notifier|Prefs|Libraries|Collections|Pane|Promise|Utilities)|ChromeUtils|Services|Components)\s*\.\s*[A-Za-z_$][\w$]*")
        js = 0
        for member in members:
            if not member.filename.lower().endswith((".js", ".mjs", ".ts", ".xhtml", ".xul")):
                continue
            js += 1
            data = z.read(member).decode("utf-8", errors="replace")
            api_names.update(re.sub(r"\s+", "", a) for a in api_re.findall(data))
            for key, pattern in PATTERNS.items():
                if pattern.search(data):
                    features[key] += 1
        return {"archive": path.name, "sha256": digest, "bytes": size,
                "entry_count": len(members), "expanded_bytes": expanded,
                "largest_entry": largest, "host_budget_ok": host_budget_ok, "manifest_version": manifest.get("manifest_version"),
                "version": manifest.get("version"), "zotero": zotero,
                "bootstrap_js": "bootstrap.js" in z.namelist(), "scanned_member_count": js,
                "feature_member_counts": features, "api_reference_names": sorted(api_names)[:300], "executed": False}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("xpi", nargs="+", type=Path)
    args = parser.parse_args()
    for p in args.xpi:
        print(json.dumps(inspect(p), ensure_ascii=False, indent=2))
