param(
    [switch]$Uninstall
)

$startupDir = [Environment]::GetFolderPath("Startup")
$lnkPath = Join-Path $startupDir "PC-Hub-Smart-Desk.lnk"
$exePath = Join-Path $PSScriptRoot "pc-hub.exe"

if ($Uninstall) {
    if (Test-Path $lnkPath) {
        Remove-Item $lnkPath -Force
        Write-Host "Da go khoi dong cung Windows: $lnkPath" -ForegroundColor Yellow
    } else {
        Write-Host "Khong tim thay shortcut khoi dong."
    }
    exit 0
}

if (-not (Test-Path $exePath)) {
    Write-Error "Khong tim thay $exePath"
    exit 1
}

$ws = New-Object -ComObject WScript.Shell
$sc = $null
try {
    $sc = $ws.CreateShortcut($lnkPath)
    $sc.TargetPath = $exePath
    $sc.WorkingDirectory = $PSScriptRoot
    $sc.Description = "PC Hub v4 (Rust) - Smart Desk & SM-G5700 Controller"
    $sc.Save()
} finally {
    if ($sc) { [void][System.Runtime.InteropServices.Marshal]::ReleaseComObject($sc) }
    if ($ws) { [void][System.Runtime.InteropServices.Marshal]::ReleaseComObject($ws) }
}

Write-Host "Da cai dat PC Hub (Rust) tu dong khoi dong cung Windows:" -ForegroundColor Green
Write-Host "  Shortcut: $lnkPath"
Write-Host "  Target  : $exePath"
