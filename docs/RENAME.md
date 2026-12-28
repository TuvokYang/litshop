# litshop naming and compatibility

New desktop binary: `litshop-gui.exe`; command-line binary: `litshop.exe`. The Cargo workspace and package identifiers use `litshop-*`, the desktop app ID is `org.litshop.desktop`, and the native ACP extension is `litshop.researchTools` with `_litshop/research/list` and `_litshop/research/call`. Update third-party ACP adapters to the new names.

New Windows libraries default to the actual Documents folder under `litshop`. The old library directory is recognized when present, without moving or deleting it. Other prior configuration files may need explicit reconfiguration; no automatic credential or consent migration occurs.

The .lit suffix and storage/encryption wire formats intentionally remain unchanged to preserve existing library and remote recovery compatibility. Previously linked Writer files keep their existing property namespace; newly linked documents use the new namespace.

Project source is MITNC-1.0, not an OSI-approved open-source license. Existing third-party notices retain their terms. Validation outputs and standalone measurement harnesses stay outside the source repository.
