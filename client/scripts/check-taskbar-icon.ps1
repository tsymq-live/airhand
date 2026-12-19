# Exercise the same resource identifiers used by Explorer without starting a host.
$ErrorActionPreference = 'Stop'
$exe = (Resolve-Path "$PSScriptRoot/../src-tauri/target/release/airhand-plus.exe").Path
Add-Type -AssemblyName System.Drawing
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
using System.Text;
public static class ShellResources {
    [DllImport("shell32.dll", CharSet = CharSet.Unicode, ExactSpelling = true)]
    public static extern uint ExtractIconExW(string path, int index, out IntPtr large, out IntPtr small, uint count);
    [DllImport("user32.dll")]
    public static extern bool DestroyIcon(IntPtr icon);
    [DllImport("shlwapi.dll", CharSet = CharSet.Unicode, ExactSpelling = true)]
    public static extern int SHLoadIndirectString(string path, StringBuilder output, uint size, IntPtr reserved);
}
'@

function Read-IconHashes([int]$index) {
    $large = $small = [IntPtr]::Zero
    try {
        $count = [ShellResources]::ExtractIconExW($exe, $index, [ref]$large, [ref]$small, 1)
        # A single group can yield two icons when both output sizes are requested.
        Write-Host "Icon index $index returned $count icons"
        if ($count -eq 0 -or $count -eq [uint32]::MaxValue) {
            throw "Cannot extract icon $index from $exe (result $count)"
        }
        foreach ($handle in @($large, $small)) {
            if ($handle -eq [IntPtr]::Zero) { throw "Missing icon size for $index" }
            $bitmap = [Drawing.Icon]::FromHandle($handle).ToBitmap()
            $stream = [IO.MemoryStream]::new()
            try {
                $bitmap.Save($stream, [Drawing.Imaging.ImageFormat]::Png)
                [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($stream.ToArray()))
            } finally {
                $stream.Dispose()
                $bitmap.Dispose()
            }
        }
    } finally {
        foreach ($handle in @($large, $small)) {
            if ($handle -ne [IntPtr]::Zero) { [void][ShellResources]::DestroyIcon($handle) }
        }
    }
}

$main = Read-IconHashes 0
$remote = Read-IconHashes -index (-32513)
if ($main.Count -ne 2 -or $remote.Count -ne 2) {
    throw 'Expected both large and small icons for each group'
}
if ($main[0] -eq $remote[0] -or $main[1] -eq $remote[1]) {
    throw 'Remote and default icons must differ at both sizes'
}
$name = [Text.StringBuilder]::new(256)
$result = [ShellResources]::SHLoadIndirectString("@$exe,-32514", $name, 256, [IntPtr]::Zero)
if ($result -ne 0 -or $name.ToString() -ne 'Airhand Plus Remote') {
    throw "Cannot load remote taskbar name (HRESULT $result)"
}
Write-Host "Verified distinct large and small taskbar icons for $name"
