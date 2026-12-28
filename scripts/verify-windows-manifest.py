#!/usr/bin/env python3
"""Fail closed unless the GUI/CLI PE subsystem and GUI v6 manifest are correct."""
from pathlib import Path
import hashlib
import struct
import sys
import xml.etree.ElementTree as ET

def pe_header(b, expected):
    """PE32/PE32+ image subsystem at the defined optional-header offset."""
    def require(ok, msg):
        if not ok:
            raise ValueError(msg)
    require(len(b) >= 64 and b[:2] == b"MZ", "not an MZ executable")
    pe = struct.unpack_from("<I", b, 0x3c)[0]
    require(64 <= pe and pe + 24 <= len(b) and b[pe:pe + 4] == b"PE\0\0",
            "not a PE executable")
    sections = struct.unpack_from("<H", b, pe + 6)[0]
    optional_size, characteristics = struct.unpack_from("<HH", b, pe + 20)
    require(characteristics & 0x0002 and not characteristics & 0x2000,
            "PE is not an executable image")
    opt = pe + 24
    require(optional_size >= 70 and opt + optional_size <= len(b),
            "truncated optional PE header")
    magic = struct.unpack_from("<H", b, opt)[0]
    require(magic in (0x10b, 0x20b), "invalid optional PE header")
    subsystem = struct.unpack_from("<H", b, opt + 68)[0]
    names = {2: "Windows GUI", 3: "Windows CUI"}
    require(subsystem == expected,
            f"expected {names[expected]} subsystem {expected}, got {subsystem}")
    require(sections > 0 and opt + optional_size + sections * 40 <= len(b),
            "missing or truncated PE section table")
    return opt, optional_size, magic, sections, {"subsystem": subsystem, "subsystem_name": names[subsystem]}


def verify_cli(path):
    b = path.read_bytes()
    _, _, _, _, fields = pe_header(b, 3)
    return {"pe": str(path), "pe_sha256": hashlib.sha256(b).hexdigest(), **fields}


def verify(path):
    b = path.read_bytes()
    def require(ok, msg):
        if not ok:
            raise ValueError(msg)
    def u16(x):
        return struct.unpack_from("<H", b, x)[0]
    def u32(x):
        return struct.unpack_from("<I", b, x)[0]
    opt, optional_size, magic, sections, fields = pe_header(b, 2)
    directory = opt + (112 if magic == 0x20b else 96)
    require(directory + 24 <= opt + optional_size, "missing PE resource directory")
    rva, size = struct.unpack_from("<II", b, directory + 16)
    require(rva and size, "no embedded resource directory")
    tab = opt + optional_size
    mappings = []
    for i in range(sections):
        vs, va, raw_size, raw = struct.unpack_from("<IIII", b, tab + i * 40 + 8)
        mappings.append((va, raw_size, raw))
    def offset(address, length):
        for va, span, raw in mappings:
            if va <= address and address + length <= va + span:
                result = raw + (address - va)
                require(result + length <= len(b), "truncated PE section")
                return result
        raise ValueError("unmapped PE resource")
    def resource_offset(rel, length):
        require(rel + length <= size, "resource structure outside directory")
        return offset(rva + rel, length)
    def entries(rel):
        h = resource_offset(rel, 16)
        count = u16(h + 12) + u16(h + 14)
        start = resource_offset(rel + 16, count * 8)
        return [struct.unpack_from("<II", b, start + i * 8) for i in range(count)]
    def child(rel, id_):
        found = [v for n, v in entries(rel) if n == id_]
        require(len(found) == 1 and found[0] & 0x80000000,
                f"expected resource directory id {id_}")
        return found[0] & 0x7fffffff
    lang = child(child(0, 24), 1)
    leaves = entries(lang)
    require(leaves, "missing manifest payload")
    digests = []
    for language, v in leaves:
        require(not (v & 0x80000000), "unexpected manifest subdirectory")
        data = resource_offset(v, 16)
        ptr, length = struct.unpack_from("<II", b, data)
        require(0 < length <= 128 * 1024, "unexpected manifest size")
        xml = b[offset(ptr, length):offset(ptr, length) + length]
        # mt.exe can emit UTF-16; preserve complete code units when trimming
        # an optional NUL terminator. GNU windres keeps source UTF-8 bytes.
        if xml.startswith((b"\xff\xfe", b"\xfe\xff", b"<\0?\0", b"\0<\0?")):
            while xml.endswith(b"\0\0") and len(xml) % 2 == 0:
                xml = xml[:-2]
        else:
            xml = xml.rstrip(b"\0")
        root = ET.fromstring(xml)
        asm = "{urn:schemas-microsoft-com:asm.v1}"
        require(root.tag == asm + "assembly", "not a Win32 assembly manifest")
        deps = root.findall(f"./{asm}dependency/{asm}dependentAssembly/{asm}assemblyIdentity")
        matches = [x for x in deps if x.attrib.get("name") == "Microsoft.Windows.Common-Controls"]
        require(len(matches) == 1, "missing or duplicate Common Controls dependency")
        dep = matches[0].attrib
        require(dep.get("version") == "6.0.0.0" and dep.get("publicKeyToken") == "6595b64144ccf1df"
                and dep.get("type") == "win32", "incorrect Common Controls v6 identity")
        require(dep.get("processorArchitecture") in ("*", "amd64", "x86", "arm64"), "invalid dependency architecture")
        digests.append({"language": language, "manifest_sha256": hashlib.sha256(xml).hexdigest()})
    return {"pe": str(path), "pe_sha256": hashlib.sha256(b).hexdigest(), "resource_type": 24, "resource_id": 1,
            "common_controls": "6.0.0.0", "manifests": digests, **fields}

if __name__ == "__main__":
    import argparse
    import json
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("gui", nargs="?", type=Path)
    parser.add_argument("--cli", type=Path, help="also verify the console-subsystem CLI")
    args = parser.parse_args()
    if args.gui is None and args.cli is None:
        parser.error("provide litshop-gui.exe or --cli litshop.exe")
    try:
        if args.gui is not None:
            result = verify(args.gui)
            if args.cli is not None:
                result["cli"] = verify_cli(args.cli)
        else:
            result = verify_cli(args.cli)
        print(json.dumps(result, indent=2))
    except (ValueError, OSError, struct.error, ET.ParseError, AssertionError) as e:
        sys.exit(f"Windows manifest verification failed: {e}")
