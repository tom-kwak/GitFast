# Usage: pwsh scripts/ci-hang-dump.ps1 -Out <file> [-After 120] [-Every 20]
#
# Runs in the background on the Windows CI runner while the tests run. A
# test process (target\debug\deps\*.exe) still alive after -After seconds
# is written to -Out once: its command line (the test's name), every
# process it started and still has, and, when the Windows debugger cdb is
# installed, the stack of each of its threads. ci.yml prints -Out after the
# tests, so a hang that nextest kills leaves a record of where it stood.
param(
    [Parameter(Mandatory)] [string] $Out,
    [int] $After = 120,
    [int] $Every = 20
)

$cdb = Get-ChildItem -ErrorAction SilentlyContinue `
    "${env:ProgramFiles(x86)}\Windows Kits\10\Debuggers\x64\cdb.exe",
    "$env:ProgramFiles\Windows Kits\10\Debuggers\x64\cdb.exe" |
    Select-Object -First 1
$seen = @{}

function Write-Tree($all, $parent, $depth) {
    foreach ($c in $all | Where-Object { $_.ParentProcessId -eq $parent }) {
        $age = [int]((Get-Date) - $c.CreationDate).TotalSeconds
        "{0}{1} pid {2}, {3}s: {4}" -f ('  ' * $depth), $c.Name, $c.ProcessId, $age, $c.CommandLine
        Write-Tree $all $c.ProcessId ($depth + 1)
    }
}

while ($true) {
    $all = @(Get-CimInstance Win32_Process)
    $now = Get-Date
    foreach ($p in $all) {
        if ($p.ExecutablePath -notlike '*\target\debug\deps\*') { continue }
        if ($seen.ContainsKey($p.ProcessId)) { continue }
        if (($now - $p.CreationDate).TotalSeconds -lt $After) { continue }
        $seen[$p.ProcessId] = $true
        & {
            "===== $($now.ToString('HH:mm:ss')) still running after ${After}s: pid $($p.ProcessId)"
            $p.CommandLine
            '--- processes it started (still alive)'
            Write-Tree $all $p.ProcessId 1
            if ($cdb) {
                '--- thread stacks'
                # -pv: attach without stopping the process for good; q detaches.
                & $cdb.FullName -pv -p $p.ProcessId -c '~*kn 60; q' 2>&1
            } else {
                '--- no cdb on this runner: no thread stacks'
            }
            ''
        } | Out-File -Append -Encoding utf8 $Out
    }
    Start-Sleep -Seconds $Every
}
