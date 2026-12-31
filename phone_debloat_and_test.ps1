param(
    [ValidateSet("debloat", "restore-apps", "brightness-test", "open-hub")]
    [string]$Mode = "debloat",
    [int]$HubPort = 8765,
    [switch]$IncludeChinaSocial
)

function Resolve-AdbExe {
    $candidates = @(
        $(if ($env:ANDROID_HOME) { Join-Path $env:ANDROID_HOME "platform-tools\adb.exe" }),
        $(if ($env:ANDROID_SDK_ROOT) { Join-Path $env:ANDROID_SDK_ROOT "platform-tools\adb.exe" }),
        "$env:LOCALAPPDATA\Android\Sdk\platform-tools\adb.exe"
    ) | Where-Object { $_ -and (Test-Path $_) }
    $found = $candidates | Select-Object -First 1
    if ($found) { return $found }
    $cmd = Get-Command adb -ErrorAction SilentlyContinue
    if ($cmd) { return $cmd.Source }
    return $null
}

$adb = Resolve-AdbExe
if (-not $adb) {
    Write-Error "Khong tim thay adb.exe (hay dat ANDROID_HOME hoac them platform-tools vao PATH)."
    exit 1
}

$devs = & $adb devices
if ($devs -notmatch "\s+device\b") {
    Write-Error "Chua thay dien thoai SM-G5700 ket noi ADB (hay bat nguon dien thoai va cam cap USB)."
    exit 1
}

# Danh sach app rac Trung Quoc & Samsung nang (giu nguyen Camera, Gallery, Settings, Browser, Play Store, SystemUI)
$chinaAndBloat = @(
    "com.baidu.searchbox",
    "com.mobilesrepublic.sohu.launcher",
    "com.samsung.hongbaoassistant",
    "com.samsung.android.app.withtv",
    "com.samsung.android.app.music.chn",
    "com.samsung.android.productsearch",
    "com.samsung.android.globalroaming",
    "com.samsung.android.voc",
    "com.sec.android.app.shealth",
    "com.samsung.android.scloud",
    "com.samsung.android.oneconnect",
    "com.samsung.android.weather",
    "com.sec.android.daemonapp",
    "com.samsung.android.app.sreminder",
    "com.samsung.android.app.simplesharing",
    "com.sec.android.easyMover.Agent",
    "com.samsung.app.newtrim",
    "com.samsung.android.email.provider",
    "com.microsoft.office.word",
    "com.microsoft.office.excel",
    "com.microsoft.office.powerpoint"
)

$chinaSocial = @(
    "com.tencent.mm",
    "com.eg.android.AlipayGphone",
    "com.zhiliaoapp.musically"
)

$targets = @($chinaAndBloat)
if ($IncludeChinaSocial) {
    $targets += $chinaSocial
}

switch ($Mode) {
    "debloat" {
        Write-Host "=== DON GON APP RAC TRUNG QUOC & BLOATWARE (AN TOAN, KHONG ROOT) ===" -ForegroundColor Cyan
        $lines = @()
        foreach ($pkg in $targets) {
            $lines += "if pm path $pkg >/dev/null 2>&1; then am force-stop $pkg; pm disable-user --user 0 $pkg; fi"
        }
        # Bao dam Camera goc van bat
        $lines += "echo '--- KIEM TRA CAMERA GOC ---'"
        $lines += "pm list packages -e | grep -i camera"
        ($lines -join "`n") | & $adb shell
    }

    "restore-apps" {
        Write-Host "=== BAT LAI CAC APP DA TAT ===" -ForegroundColor Yellow
        $all = $chinaAndBloat + $chinaSocial
        $lines = @()
        foreach ($pkg in $all) {
            $lines += "pm enable $pkg 2>/dev/null"
        }
        ($lines -join "`n") | & $adb shell
    }

    "brightness-test" {
        Write-Host "=== DO DIEN AP AN TOAN THEO TUNG MUC DO SANG (TU DUNG NEU < 3.45V) ===" -ForegroundColor Cyan
        $script = @'
settings put system screen_brightness_mode 0
settings put system screen_off_timeout 300000
settings put global stay_on_while_plugged_in 7
input keyevent 224
sleep 1
last_safe=2
echo "Step | Brightness | Voltage(V) | Current(mA) | USB_Max(mA) | Ket_Qua"
for b in 10 40 80 120 160 200 255; do
  settings put system screen_brightness $b
  sleep 3
  v=$(cat /sys/class/power_supply/battery/voltage_now)
  i=$(cat /sys/class/power_supply/battery/current_now)
  m=$(cat /sys/class/power_supply/s2mu005-charger/current_max)
  v_mv=$((v / 1000))
  if [ "$v_mv" -lt 3450 ]; then
    echo "STOP | $b/255 | ${v_mv}mV | ${i}mA | ${m}mA | NGUY HIEM (<3.45V) -> Ha ve $last_safe"
    settings put system screen_brightness $last_safe
    break
  elif [ "$v_mv" -lt 3580 ]; then
    echo "WARN | $b/255 | ${v_mv}mV | ${i}mA | ${m}mA | SAT NGUONG (nen giu <= $last_safe)"
    if [ "$last_safe" -eq 2 ]; then last_safe=$b; fi
  else
    echo "OK   | $b/255 | ${v_mv}mV | ${i}mA | ${m}mA | AN TOAN"
    last_safe=$b
  fi
done
echo "MUC DO SANG AN TOAN TOI DA HIEN TAI: $last_safe/255"
'@
        $script | & $adb shell
    }

    "open-hub" {
        Write-Host "=== MO PC HUB DASHBOARD TREN SM-G5700 QUA USB ADB REVERSE ===" -ForegroundColor Green
        & $adb reverse "tcp:$HubPort" "tcp:$HubPort"
        & $adb shell "settings put global stay_on_while_plugged_in 7; input keyevent 224; am start -a android.intent.action.VIEW -d http://127.0.0.1:$HubPort"
    }
}
