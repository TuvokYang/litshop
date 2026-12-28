#!/usr/bin/env python3
"""Fail closed if the V1 acceptance evidence has not been recorded."""
import json, sys
from pathlib import Path
p=Path(__file__).resolve().parent.parent/"docs"/"V1_ACCEPTANCE.json"
d=json.loads(p.read_text())
failed=[]
for item in d["features"]:
    if item["status"]!="passed" or not item["evidence"]:
        failed.append(f"{item['id']}: {item['title']} ({item['status']}, {len(item['evidence'])} evidence)")
if failed:
    print("V1 RELEASE BLOCKED — unresolved acceptance gates:")
    print("\n".join(failed))
    sys.exit(1)
print("Recorded acceptance entries are complete. Verify referenced evidence independently before release.")
