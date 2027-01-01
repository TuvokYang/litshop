param(
    [Parameter(Mandatory=$true)][ValidateSet("LocalAppData","Inspect")][string]$Mode,
    [Int64]$Root = 0,
    [Int64]$Child = 0,
    [int]$OwnerPid = 0,
    [int]$ChildPid = 0,
    [string]$Allowed = ""
)
$ErrorActionPreference = "Stop"
[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false)
if ($Mode -eq "LocalAppData") {
    # Same actual Known Folder authority as Core library_location.rs.
    Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class FixtureKnownFolder {
    [DllImport("shell32.dll")] private static extern int SHGetKnownFolderPath(
        ref Guid id, uint flags, IntPtr token, out IntPtr value);
    public static string LocalAppData() {
        Guid id = new Guid("F1B32785-6FBA-4FCF-9D55-7B8E7F157091");
        IntPtr value = IntPtr.Zero;
        try {
            if (SHGetKnownFolderPath(ref id,0x4000,IntPtr.Zero,out value) != 0 || value == IntPtr.Zero)
                throw new InvalidOperationException("LocalAppData unavailable");
            return Marshal.PtrToStringUni(value);
        } finally { if(value != IntPtr.Zero) Marshal.FreeCoTaskMem(value); }
    }
}
'@
    $path = [FixtureKnownFolder]::LocalAppData()
    if ([string]::IsNullOrEmpty($path)) { throw "LocalAppData unavailable" }
    @{ path = $path } | ConvertTo-Json -Compress
    exit 0
}
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes, WindowsBase
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class FixtureWindowWitness {
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll")] public static extern bool IsChild(IntPtr parent, IntPtr child);
    [DllImport("user32.dll")] public static extern IntPtr GetAncestor(IntPtr h, uint flags);
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr context);
    [StructLayout(LayoutKind.Sequential)] public struct RECT {public int L,T,R,B;}
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
    public static uint Owner(IntPtr h) {uint pid; GetWindowThreadProcessId(h,out pid); return pid;}
}
'@
[void][FixtureWindowWitness]::SetProcessDpiAwarenessContext([IntPtr](-4))
$rootH = [IntPtr]$Root
$childH = [IntPtr]$Child
$ids = @{}
foreach ($part in ($Allowed -split ",")) {
    if ($part -notmatch '^([1-9][0-9]*):([1-9][0-9]*)$') { throw "Invalid permitted identity" }
    $id = [int]$Matches[1]
    if ($ids.ContainsKey($id)) { throw "Duplicate permitted process" }
    $ids[$id] = [Int64]$Matches[2]
}
if ($ids.Count -gt 128 -or -not $ids.ContainsKey($OwnerPid) -or -not $ids.ContainsKey($ChildPid)) {
    throw "Missing exact permitted identity"
}
function Test-LiveIdentity([int]$Id) {
    if (-not $ids.ContainsKey($Id)) { return $false }
    try {
        $p = [Diagnostics.Process]::GetProcessById($Id)
        try { return (-not $p.HasExited -and $p.StartTime.ToFileTimeUtc() -eq $ids[$Id]) }
        finally { $p.Dispose() }
    } catch { return $false }
}
function Test-WindowWitness {
    if (-not (Test-LiveIdentity $OwnerPid) -or -not (Test-LiveIdentity $ChildPid) -or
        [FixtureWindowWitness]::Owner($rootH) -ne $OwnerPid -or
        [FixtureWindowWitness]::Owner($childH) -ne $ChildPid -or
        [FixtureWindowWitness]::GetForegroundWindow() -ne $rootH -or
        -not [FixtureWindowWitness]::IsWindowVisible($rootH) -or
        -not [FixtureWindowWitness]::IsWindowVisible($childH) -or
        -not [FixtureWindowWitness]::IsChild($rootH,$childH) -or
        [FixtureWindowWitness]::GetAncestor($childH,2) -ne $rootH) { throw "Exact visible renderer witness changed" }
}
Test-WindowWitness
$r = New-Object FixtureWindowWitness+RECT
if (-not [FixtureWindowWitness]::GetWindowRect($childH,[ref]$r)) { throw "Renderer rectangle unavailable" }
# Do not search the desktop, invoke patterns, write automation properties, or return arbitrary text.
$known = @("File","Edit","View","Tools","Help","Cedar Native Study","Maple Native Report",
           "Open attachment: fixture-reader.md")
$names = [Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
$hasDocument = $false
$walker = [Windows.Automation.TreeWalker]::RawViewWalker
$queue = [Collections.Generic.Queue[object]]::new()
$start = [Windows.Automation.AutomationElement]::FromHandle($childH)
if ($null -eq $start) { throw "Renderer has no UI Automation provider" }
$queue.Enqueue(@{ item=$start; depth=0 })
$count = 0
while ($queue.Count -gt 0) {
    $entry = $queue.Dequeue()
    $e = $entry.item
    $count++
    if ($count -gt 2048 -or $entry.depth -gt 32) { throw "UIA traversal exceeded fixture bounds" }
    # Identity must be authorized before reading names or traversing the fragment.
    if (-not (Test-LiveIdentity ([int]$e.Current.ProcessId))) { throw "Foreign UIA fragment refused" }
    $b = $e.Current.BoundingRectangle
    if (-not $e.Current.IsOffscreen -and -not $b.IsEmpty -and $b.Width -gt 0 -and $b.Height -gt 0 -and
        $b.Left -lt $r.R -and $b.Right -gt $r.L -and $b.Top -lt $r.B -and $b.Bottom -gt $r.T) {
        if ($e.Current.ControlType -eq [Windows.Automation.ControlType]::Document) { $hasDocument = $true }
        $name = $e.Current.Name
        if ($known -ccontains $name) { [void]$names.Add($name) }
    }
    $next = $walker.GetFirstChild($e)
    while ($null -ne $next) {
        if ($queue.Count + $count -ge 2048) { throw "UIA node budget" }
        $queue.Enqueue(@{ item=$next; depth=($entry.depth+1) })
        $next = $walker.GetNextSibling($next)
    }
}
Test-WindowWitness
@{schema=1;hwnd=$Child;pid=$ChildPid;document=$hasDocument;names=@($names)} | ConvertTo-Json -Compress
