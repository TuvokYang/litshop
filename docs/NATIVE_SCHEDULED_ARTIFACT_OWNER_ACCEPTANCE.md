# Scheduled artifact owner: explicit local acceptance build

The ordinary native workbench feature and default product builds leave this
lane disabled. The extra Cargo feature `native-artifact-owner-test` enables
it only in a debug build of the actual native workbench, not in release builds
(including release builds with that feature explicitly supplied).

Build the same approved Angular workbench output with the **completed real
native artifact owner consumer**, and its exact asset manifest. Use the
existing operator-approved local library/research/config roots and native
workbench approval flow; the feature does not create them or grant permissions.

For source checking the exact additional feature:

```text
cargo check --locked --offline --target x86_64-pc-windows-msvc -p litshop-gui --features native-artifact-owner-test
```

The debug owner acceptance build uses the same feature without `--release`.
Keep the standard native host asset-manifest verification and existing
explicit research root/actual Workbench selection gate. Do not expose a web
route, substitute a mock runner, grant new tool permissions, or provide a
renderer-side capability switch.

An actual reviewed running scheduled task must commit a bounded artifact via
the current owner tool grant. Its independently reviewed READ permission is
still necessary. Open/Preview/Diff are exact receipt-scoped, one-use private
owner messages; each content read repeats the durable byte proof. A task
closing or changing, a revoked lease, a stale selection, or a concealed
window must retire the old route. The feature must not make archived tasks,
the ordinary HTTP preview, or unreviewed arbitrary paths readable.

For a joined acceptance run, verify the actual task's committed text file and a
replacement's before/after diff, same-task refresh with new handles and
unchanged expiry, task switch/cancel, and rejection of guessed handles or
stale requests. Distinguish source-level checks from executed acceptance.
