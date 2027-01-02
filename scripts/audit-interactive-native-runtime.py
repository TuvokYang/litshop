#!/usr/bin/env python3
"""Offline, read-only evidence for the currently pinned native artifact HOLD.

This never starts a browser or changes configuration. An exit status of 0
means the known source-level blockers were reproduced, NOT isolation passed.
Missing, altered, updated or unknown sources fail closed (exit 1).
"""
from __future__ import annotations

import argparse
import hashlib
import json
import re
import sys
import tarfile
import tomllib
from pathlib import Path

PINNED = {
    "wry": "0.54.2",
    "webview2-com": "0.38.0",
    "webview2-com-sys": "0.38.2",
}
MAX_MEMBER = 16 * 1024 * 1024

class AuditError(Exception):
    pass

def require(condition: bool, reason: str) -> None:
    if not condition:
        raise AuditError(reason)

def verified_archive(lock: dict, cache: Path, name: str) -> Path:
    matches = [p for p in lock.get("package", []) if p.get("name") == name
               and p.get("version") == PINNED[name]]
    require(len(matches) == 1, f"unknown_{name}_pin")
    checksum = matches[0].get("checksum")
    require(matches[0].get("source") == "registry+https://github.com/rust-lang/crates.io-index"
            and isinstance(checksum, str) and re.fullmatch(r"[a-f0-9]{64}", checksum) is not None,
            f"unverified_{name}_pin")
    archive = cache / f"{name}-{PINNED[name]}.crate"
    try:
        with archive.open("rb") as file:
            actual = hashlib.file_digest(file, "sha256").hexdigest()
    except OSError as err:
        raise AuditError(f"missing_{name}_archive") from err
    require(actual == checksum, f"mismatched_{name}_checksum")
    return archive

def member_text(archive: Path, name: str, member: str) -> str:
    # No archive extraction, file creation, member path resolution, symlink
    # following, subprocess, or network access.
    path=f"{name}-{PINNED[name]}/{member}"
    try:
        with tarfile.open(archive, "r:gz") as tar:
            matches = [m for m in tar.getmembers() if m.name == path]
            require(len(matches)==1 and matches[0].isfile() and 0 < matches[0].size <= MAX_MEMBER,
                    f"invalid_{name}_source_member")
            file=tar.extractfile(matches[0])
            require(file is not None, f"unreadable_{name}_source_member")
            data=file.read(MAX_MEMBER + 1)
            require(len(data)==matches[0].size, f"incomplete_{name}_source_member")
            return data.decode("utf-8", errors="strict")
    except (tarfile.TarError, UnicodeError, OSError) as err:
        raise AuditError(f"unreadable_{name}_source_member") from err

def rust_impl_methods(text: str, name: str) -> set[str]:
    match = re.search(rf"^impl {re.escape(name)} \{{\n(.*?)^\}}$", text, re.M | re.S)
    require(match is not None, f"unknown_{name}_impl")
    return set(re.findall(r"^\s*pub unsafe fn ([A-Za-z0-9_]+)\s*[<(]", match.group(1), re.M))

def method_inventory(bindings: str) -> dict[str, list[str]]:
    expected = {
        "ICoreWebView2WebResourceRequestedEventArgs": {
            "Request", "Response", "SetResponse", "GetDeferral", "ResourceContext"},
        "ICoreWebView2WebResourceRequestedEventArgs2": {"RequestedSourceKind"},
        "ICoreWebView2WebResourceRequest": {
            "Uri", "SetUri", "Method", "SetMethod", "Content", "SetContent", "Headers"},
    }
    for interface, expected_methods in expected.items():
        require(rust_impl_methods(bindings, interface) == expected_methods, f"changed_{interface}_contract")
    args_versions=set(re.findall(r"^impl (ICoreWebView2WebResourceRequestedEventArgs\d*) \{",bindings,re.M))
    request_versions=set(re.findall(r"^impl (ICoreWebView2WebResourceRequest\d*) \{",bindings,re.M))
    require(args_versions==set(expected)-{"ICoreWebView2WebResourceRequest"},
            "changed_request_event_interface_versions")
    require(request_versions=={"ICoreWebView2WebResourceRequest"}, "changed_request_interface_versions")
    # Frame identity exists in other, independent callbacks, but cannot be
    # correlated with these request event objects by any API here.
    require("FrameId" in rust_impl_methods(bindings, "ICoreWebView2_20"), "unknown_top_frame_identity")
    require("FrameId" in rust_impl_methods(bindings, "ICoreWebView2Frame5"), "unknown_child_frame_identity")
    require("add_NavigationStarting" in rust_impl_methods(bindings, "ICoreWebView2Frame2"),
            "unknown_child_navigation_event")
    require("AddWebResourceRequestedFilterWithRequestSourceKinds"
            in rust_impl_methods(bindings, "ICoreWebView2_22"), "unknown_resource_source_filter")
    require({"IsRedirected","NavigationId","SetCancel"}.issubset(
         rust_impl_methods(bindings,"ICoreWebView2NavigationStartingEventArgs")),
         "unknown_navigation_event_contract")
    return {key: sorted(methods) for key,methods in expected.items()}

def audit(lock_file: Path, cache: Path) -> dict:
    try:
        with lock_file.open("rb") as file:
            lock=tomllib.load(file)
    except (OSError,ValueError) as err:
        raise AuditError("invalid_lock") from err
    archives={name: verified_archive(lock,cache,name) for name in PINNED}
    source=member_text(archives["wry"],"wry","src/webview2/mod.rs")
    bindings=member_text(archives["webview2-com-sys"],"webview2-com-sys","src/bindings.rs")
    # The pinned Wry installs the bridge before any user URL is loaded.
    init_start=source.find("fn init_webview(")
    init_end=source.find("unsafe fn set_webview_settings(",init_start)
    require(0<=init_start<init_end, "unknown_wry_init")
    init=source[init_start:init_end]
    require("// IPC handler\n    unsafe { Self::attach_ipc_handler(&webview, &mut attributes, &mut token)? };" in init,
            "changed_wry_unconditional_ipc_init")
    ipc_start=source.find("unsafe fn attach_ipc_handler(")
    ipc_end=source.find("unsafe fn attach_custom_protocol_handler(",ipc_start)
    require(0<=ipc_start<ipc_end,"unknown_wry_ipc_handler")
    ipc=source[ipc_start:ipc_end]
    install=ipc.find("Object.defineProperty(window, 'ipc'")
    optional=ipc.find("let ipc_handler = attributes.ipc_handler.take();")
    require("window.chrome.webview.postMessage(s)" in ipc
            and "webview.add_WebMessageReceived(" in ipc and 0<=install<optional,
            "changed_wry_ipc_mapping")
    nav_start=source.find("// Navigation handler")
    nav_end=source.find("let new_window_req_handler",nav_start)
    require(0<=nav_start<nav_end,"unknown_wry_navigation_handler")
    nav=source[nav_start:nav_end]
    require("webview.add_NavigationStarting(" in nav and "nav_callback(uri)" in nav
            and "args.SetCancel(!allow)" in nav and "FrameNavigationStarting" not in nav
            and "IsRedirected" not in nav,
            "changed_wry_navigation_mapping")
    require("webview.AddWebResourceRequestedFilter(&filter, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL)" in source,
            "changed_wry_resource_filter_fallback")
    require("env.CreateCoreWebView2Controller(hwnd, &handler)" in source,
            "changed_wry_controller_fallback")
    return {
        "schema":"litshop.native-artifact-source-audit.v1",
        "status":"known_blockers_reproduced",
        "launch_authorized":False,
        "native_isolation_tested":False,
        "pinned":PINNED,
        "observed":{
            "wry_unconditional_web_message_bridge":True,
            "wry_uri_only_top_navigation":True,
            "wry_older_resource_filter_and_controller_fallback":True,
            "webview2_resource_source_filter_has_no_exact_frame_or_navigation_identity":True,
            "webview2_resource_callback_methods":method_inventory(bindings),
        },
        "required":"separate_runtime_acceptance",
    }

def main() -> int:
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--lock", required=True, type=Path)
    parser.add_argument("--cargo-cache", required=True, type=Path)
    args=parser.parse_args()
    try:
        result=audit(args.lock,args.cargo_cache)
    except AuditError as err:
        print(json.dumps({"schema":"litshop.native-artifact-source-audit.v1",
            "status":"held_unknown","launch_authorized":False,"native_isolation_tested":False,
            "reason":str(err)},sort_keys=True))
        return 1
    print(json.dumps(result,sort_keys=True))
    return 0

if __name__ == "__main__":
    sys.exit(main())
