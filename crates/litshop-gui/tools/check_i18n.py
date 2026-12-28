#!/usr/bin/env python3
"""Static semantic-label/resource guard, not a claim of runtime/full i18n.
Raw dynamic content controls must be explicitly marked i18n::data; typed
array labels are verified by their Rust signatures at the native build gate.
"""
from pathlib import Path
import argparse, collections, json, re, sys

root = Path(__file__).resolve().parents[1]
src = root / "src"
parser = argparse.ArgumentParser()
parser.add_argument("--report", type=Path)
args = parser.parse_args()
zh = json.loads((root/"i18n/zh-CN.json").read_text())
en = json.loads((root/"i18n/en-US.json").read_text())
errors=[]
if set(zh)!=set(en): errors.append("resource key mismatch")
for k,v in zh.items():
    if len(v["compact"])!=2 or not v["full"].strip():errors.append("invalid zh-CN "+k)
    if len(en[k]["compact"].split())!=1 or not en[k]["full"].strip():errors.append("invalid en-US "+k)
    if v.get("selected",False)!=en[k].get("selected",False):errors.append("selected flag mismatch "+k)
if zh.get("coordinator-run",{}).get("compact")!="同步":errors.append("sync label must be 同步")
if en.get("coordinator-run",{}).get("compact")!="Sync":errors.append("sync English label must be Sync")

def arguments(s,i):
    depth=0;start=i;out=[]
    while i<len(s):
        c=s[i]
        if c=='"':
            m=re.match(r'"(?:\\.|[^"\\])*"',s[i:],re.S)
            if not m:return []
            i+=len(m[0]);continue
        if s.startswith('//',i):
            i=s.find('\n',i)
            if i<0:return []
            continue
        if c in '([{':depth+=1
        elif c in ')]}':
            if depth==0:
                tail=s[start:i].strip()
                if tail: out.append(tail)  # Rust permits a trailing comma.
                return out
            depth-=1
        elif c==',' and depth==0:
            out.append(s[start:i].strip());start=i+1
        i+=1
    return []

# Each of these receives ActionText rather than string from its fixed
# operation array/match. This list intentionally does not permit arbitrary
# bare string or formatting expression arguments.
typed_variables={
("stable_organization.rs","stable-org-op"),("stable_organization.rs","stable-saved-op"),
("rich_ui.rs","table-cell-op"),("rich_ui.rs","inline-mark"),("rich_ui.rs","paragraph-type"),
("rich_ui.rs","block-structure"),("rich_ui.rs","rich-template"),("package_ui.rs","package-path-commit"),
("services_ui.rs","id"),
}
counts=collections.Counter()
data_controls=[]
remaining=[]
dynamic_calls=0
remaining_dynamic=[]
all_keys=set()
for file in sorted(src.glob("*.rs")):
    s=file.read_text()
    for k in re.findall(r'i18n::(?:action|text|compact|detail)\("([^"]+)"',s):
        all_keys.add(k)
        if k not in zh:errors.append(f"{file.name}: missing key {k}")
    if file.name=="i18n.rs":continue
    for m in re.finditer(r'i18n::format_text\(',s):
        a=arguments(s,m.end())
        if len(a)!=2 or not re.fullmatch(r'"dynamic\.[a-z0-9.-]+"',a[0]):
            errors.append(f"{file.name}: dynamic template requires exact semantic key");continue
        key=a[0][1:-1];all_keys.add(key);dynamic_calls+=1
        if key not in zh:errors.append(f"{file.name}: missing template {key}");continue
        if not a[1].startswith("&[") or not a[1].endswith("]"):
            errors.append(f"{file.name}: dynamic template requires exact named array {key}");continue
        entries=arguments(a[1],2)
        names=[]
        for entry in entries:
            name=re.match(r'\(\s*"([a-zA-Z0-9_]+)"\s*,',entry)
            if not name:errors.append(f"{file.name}: invalid template argument {key}");continue
            names.append(name[1])
        for lang,res in [("zh-CN",zh),("en-US",en)]:
            template=res[key]["full"]
            slots=re.findall(r'\{([a-zA-Z0-9_]+)\}',template)
            if len(slots)!=len(set(slots)) or sorted(slots)!=sorted(names) or re.search(r'[{}]',re.sub(r'\{[a-zA-Z0-9_]+\}','',template)):
                errors.append(f"{file.name}: {lang} named placeholder mismatch {key}")
    for m in re.finditer(r'format!\(\s*"((?:[^"\\]|\\.)*[\u3400-\u9fff](?:[^"\\]|\\.)*)"',s):
        remaining_dynamic.append({"file":file.name,"line":s[:m.start()].count("\n")+1,"literal":m[1]})
    for m in re.finditer(r'\b(button|pref_button|action)\s*\(',s):
        if s[max(0,m.start()-10):m.start()].endswith(("fn ","i18n::")):continue
        a=arguments(s,m.end());at=2 if m[1]=="action" else 1
        if len(a)<=at:continue
        label=a[at]
        id_match=re.search(r'"([A-Za-z][A-Za-z0-9_.-]*)',a[0])
        binding=id_match[1].rstrip("-") if id_match else a[0]
        if "i18n::data(" in label:
            counts["explicit_user_data_rows"]+=1;data_controls.append({"file":file.name,"id":binding,"reason":"content/title/identifier selection, not command label"})
        elif "i18n::" in label:
            counts["semantic_action_controls"]+=1
        elif label in ("action","label","text") and (file.name,binding) in typed_variables:
            counts["typed_action_forwarders"]+=1
        else:
            errors.append(f"{file.name}: raw/non-audited shared {m[1]} label ({binding}): {label[:180]}")
    for m in re.finditer(r'(?:heading|muted|\.child|\.set_title|\.set_description|\.placeholder)\(\s*"([^"\n]*[\u3400-\u9fff][^"\n]*)"',s):
        # Screening only: some are diagnostics or non-visible test strings.
        remaining.append({"file":file.name,"line":s[:m.start()].count("\n")+1,"literal":m[1]})
    for m in re.finditer(r'(?:PopupMenuItem::new|\.label|pref_group|section_label)\(\s*"([^"\n]*[\u3400-\u9fff][^"\n]*)"',s):
        errors.append(f"{file.name}: raw menu/settings label {m[1]}")
# Verify known semantic switch keys in runtime helper.
s=(src/"i18n.rs").read_text()
for k in re.findall(r'=>\s*"((?:choice-|field\.|item-type\.|missing-choice)[^"]*)"',s):
    if k not in zh:errors.append("helper missing resource "+k)
report={"resource_keys":len(zh),"explicit_resource_references":len(all_keys),"counts":dict(counts),"total_shared_controls":sum(counts.values()),"data_controls":data_controls,"remaining_hardcoded_text_screening_only":remaining,"dynamic_template_calls":dynamic_calls,"remaining_dynamic_format_screening_only":remaining_dynamic,"errors":errors}
if args.report:args.report.write_text(json.dumps(report,ensure_ascii=False,indent=2)+"\n")
print(json.dumps({k:v for k,v in report.items() if k not in ("data_controls","remaining_hardcoded_text_screening_only","remaining_dynamic_format_screening_only")},ensure_ascii=False,indent=2))
print("Remaining direct Chinese text screening:",len(remaining))
print("Remaining dynamic format screening:",len(remaining_dynamic))
sys.exit(bool(errors))
