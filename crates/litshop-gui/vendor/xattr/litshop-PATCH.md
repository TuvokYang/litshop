Upstream crate xattr 0.2.3, distributed under MIT or Apache-2.0 (both licenses retained).

The old crate uses the Linux/Android alias libc::ENOATTR removed in libc 0.2.192.
The only source change is mapping missing extended attributes to the Linux/Android
standard ENODATA constant; other platforms preserve their original behavior.
This local patch is used by GPUI's old tar dependency to remain compatible with
current lockfile versions. Remove it when upstream dependencies upgrade.
