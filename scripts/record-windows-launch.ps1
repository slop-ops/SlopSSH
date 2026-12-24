param(
    [Parameter(Mandatory)]
    [string] $Executable,
    [Parameter(Mandatory)]
    [ValidateSet('msi', 'nsis')]
    [string] $Installer,
    [Parameter(Mandatory)]
    [ValidateSet('original', 'candidate')]
    [string] $Build,
    [Parameter(Mandatory)]
    [ValidateSet('clean', 'restored', 'fonts')]
    [string] $Scenario,
    [Parameter(Mandatory)]
    [string] $OutputPath,
    [ValidateRange(5, 90)]
    [int] $Seconds = 15
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
if ([Environment]::OSVersion.Platform -ne [PlatformID]::Win32NT) {
    throw 'Run this collector inside an interactive Windows session.'
}
$installedApp = Get-Item -LiteralPath $Executable
$resolvedOutput = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($OutputPath)
if ($installedApp.Extension -ne '.exe' -or $installedApp.PSIsContainer) {
    throw 'Select the installed SlopSSH executable.'
}
if (Test-Path -LiteralPath $resolvedOutput) {
    throw 'Choose a new evidence file so an earlier launch record is preserved.'
}
$appName = [IO.Path]::GetFileNameWithoutExtension($installedApp.Name)
if (Get-Process -Name $appName -ErrorAction SilentlyContinue) {
    throw 'Exit SlopSSH from its tray menu before recording another launch.'
}

if (-not ('SlopSshLaunchCapture.ConsoleWindows' -as [type])) {
    Add-Type -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;

namespace SlopSshLaunchCapture {
    public static class ConsoleWindows {
        private delegate bool WindowCallback(IntPtr window, IntPtr context);

        [DllImport("user32.dll")] private static extern bool EnumWindows(WindowCallback callback, IntPtr context);
        [DllImport("user32.dll")] private static extern bool IsWindowVisible(IntPtr window);
        [DllImport("user32.dll", CharSet = CharSet.Unicode)]
        private static extern int GetClassName(IntPtr window, StringBuilder name, int maximum);
        [DllImport("user32.dll")] private static extern uint GetWindowThreadProcessId(IntPtr window, out uint pid);

        public sealed class ConsoleWindow {
            public long Handle { get; set; }
            public uint ProcessId { get; set; }
            public string ClassName { get; set; }
        }

        public static ConsoleWindow[] Visible() {
            var results = new List<ConsoleWindow>();
            EnumWindows((window, context) => {
                if (!IsWindowVisible(window)) return true;
                var name = new StringBuilder(128);
                GetClassName(window, name, name.Capacity);
                string className = name.ToString();
                if (className != "ConsoleWindowClass" && className != "CASCADIA_HOSTING_WINDOW_CLASS")
                    return true;
                uint owner;
                GetWindowThreadProcessId(window, out owner);
                results.Add(new ConsoleWindow { Handle = window.ToInt64(), ProcessId = owner, ClassName = className });
                return true;
            }, IntPtr.Zero);
            return results.ToArray();
        }
    }
}
'@
}

function Get-SlopSshProcessSnapshot {
    Get-CimInstance -ClassName Win32_Process -Property ProcessId, ParentProcessId, Name, CreationDate |
        Select-Object ProcessId, ParentProcessId, Name, CreationDate
}

$previousWindows = [Collections.Generic.HashSet[long]]::new()
foreach ($consoleWindow in [SlopSshLaunchCapture.ConsoleWindows]::Visible()) {
    [void] $previousWindows.Add($consoleWindow.Handle)
}
$previousProcesses = @(Get-SlopSshProcessSnapshot)
$knownProcesses = @{}
foreach ($processItem in $previousProcesses) {
    $knownProcesses[[uint32]$processItem.ProcessId] = $processItem
}

$windowsSeen = [Collections.Generic.List[object]]::new()
$processesSeen = [Collections.Generic.List[object]]::new()
$started = [DateTimeOffset]::UtcNow
$timer = [Diagnostics.Stopwatch]::StartNew()
$nextProcessSample = 0
Write-Host "Launching with Explorer. Check the terminal or Settings > Terminal during the next $Seconds seconds."
$previousShell = $env:SHELL
try {
    $env:SHELL = $null
    Start-Process -FilePath "$env:WINDIR\explorer.exe" -ArgumentList ('"{0}"' -f $installedApp.FullName)
} finally {
    $env:SHELL = $previousShell
}

while ($timer.ElapsedMilliseconds -lt ($Seconds * 1000)) {
    foreach ($consoleWindow in [SlopSshLaunchCapture.ConsoleWindows]::Visible()) {
        if ($previousWindows.Add($consoleWindow.Handle)) {
            $windowsSeen.Add([pscustomobject] @{
                elapsedMs = $timer.ElapsedMilliseconds
                windowHandle = $consoleWindow.Handle
                ownerProcessId = $consoleWindow.ProcessId
                windowClass = $consoleWindow.ClassName
            })
        }
    }
    if ($timer.ElapsedMilliseconds -ge $nextProcessSample) {
        $elapsed = $timer.ElapsedMilliseconds
        foreach ($processItem in @(Get-SlopSshProcessSnapshot)) {
            $processId = [uint32]$processItem.ProcessId
            if (-not $knownProcesses.ContainsKey($processId)) {
                $knownProcesses[$processId] = $processItem
                $processesSeen.Add([pscustomobject] @{
                    elapsedMs = $elapsed
                    processId = $processItem.ProcessId
                    parentProcessId = $processItem.ParentProcessId
                    name = $processItem.Name
                    created = $processItem.CreationDate
                })
            }
        }
        $nextProcessSample = $timer.ElapsedMilliseconds + 175
    }
    Start-Sleep -Milliseconds 25
}

foreach ($consoleWindow in $windowsSeen) {
    $owner = $knownProcesses[[uint32]$consoleWindow.ownerProcessId]
    if ($owner) {
        $consoleWindow | Add-Member -NotePropertyName ownerName -NotePropertyValue $owner.Name
        $consoleWindow | Add-Member -NotePropertyName ownerParentProcessId -NotePropertyValue $owner.ParentProcessId
    }
}
foreach ($processItem in $processesSeen) {
    $parent = $knownProcesses[[uint32]$processItem.parentProcessId]
    if ($parent) {
        $processItem | Add-Member -NotePropertyName parentName -NotePropertyValue $parent.Name
    }
}

$windows = Get-CimInstance -ClassName Win32_OperatingSystem -Property Caption, Version, BuildNumber
$record = [pscustomobject] @{
    recordedUtc = $started.ToString('o')
    windowsEdition = $windows.Caption
    windowsVersion = $windows.Version
    windowsBuild = $windows.BuildNumber
    installer = $Installer
    build = $Build
    scenario = $Scenario
    applicationFileVersion = $installedApp.VersionInfo.FileVersion
    applicationSha256 = (Get-FileHash -LiteralPath $installedApp.FullName -Algorithm SHA256).Hash
    durationMs = $timer.ElapsedMilliseconds
    consoleWindows = @($windowsSeen.ToArray())
    startedProcesses = @($processesSeen.ToArray())
}
$output = [IO.File]::Open($resolvedOutput, [IO.FileMode]::CreateNew, [IO.FileAccess]::Write)
try {
    $writer = [IO.StreamWriter]::new($output)
    try { $writer.WriteLine(($record | ConvertTo-Json -Depth 6)) }
    finally { $writer.Dispose() }
} finally {
    $output.Dispose()
}
Write-Host "Recorded $($windowsSeen.Count) new visible console windows. Compare owner process IDs with the process records."
