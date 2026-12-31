param(
    [ValidateSet("status", "optimize", "restore")]
    [string]$Mode = "status"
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

function Invoke-AdbScript([string]$ShellScript) {
    $ShellScript | & $adb shell
}

switch ($Mode) {
    "status" {
        Write-Host "=== TRANG THAI PIN & DIEN AP THUC TE (SM-G5700) ===" -ForegroundColor Cyan
        $script = @'
v=$(cat /sys/class/power_supply/battery/voltage_now)
i=$(cat /sys/class/power_supply/battery/current_now)
iavg=$(cat /sys/class/power_supply/battery/current_avg)
cap=$(cat /sys/class/power_supply/battery/capacity)
temp=$(cat /sys/class/power_supply/battery/temp)
chg=$(cat /sys/class/power_supply/s2mu005-charger/current_max)
echo "Pin (%)       : ${cap}%"
echo "Dien ap (uV)  : ${v} (duoi 3400000 uV la nguy co sap nguon)"
echo "Dong tuc thoi : ${i} mA (am = dang xa pin, duong = dang sac)"
echo "Dong trung binh: ${iavg} mA"
echo "Gioi han USB  : ${chg} mA"
echo "Nhiet do      : ${temp} (x0.1 C)"
echo "Do sang       : $(settings get system screen_brightness)"
echo "Bluetooth     : $(settings get global bluetooth_on)"
echo "Low Power     : $(settings get global low_power)"
dumpsys power | grep -E "mWakefulness=|mLowPowerModeEnabled=|mPlugType="
'@
        Invoke-AdbScript $script
    }

    "optimize" {
        Write-Host "=== AP DUNG TOI UU GIAM DONG CHO PIN CHAI ===" -ForegroundColor Green
        $script = @'
settings put system screen_brightness_mode 0
settings put system screen_brightness 2
settings put system high_brightness_mode_user_enable 0
settings put system screen_mode_automatic_setting 0
settings put system screen_off_timeout 30000
settings put global window_animation_scale 0
settings put global transition_animation_scale 0
settings put global animator_duration_scale 0

settings put system vibrate_when_ringing 0
settings put system haptic_feedback_enabled 0
settings put system sound_effects_enabled 0
settings put system lockscreen_sounds_enabled 0
settings put system dtmf_tone 0
settings put global charging_sounds_enabled 0
settings put global power_sounds_enabled 0

settings put system led_indicator_charing 0
settings put system led_indicator_low_battery 0
settings put system led_indicator_missed_event 0
settings put system led_indicator_voice_recording 0

settings put system master_motion 0
settings put system motion_engine 0
settings put system motion_overturn 0
settings put system motion_pick_up_to_call_out 0
settings put system motion_merged_mute_pause 0
settings put system screen_off_pocket 0
settings put secure double_tap_to_wake 0
settings put secure wake_gesture_enabled 0
settings put secure biometrics_auto_wakeup_enabled 0

svc data disable
settings put system nearby_scanning_enabled 0
settings put global wifi_scan_always_enabled 0
settings put global wifi_wakeup_enabled 0
settings put global wifi_networks_available_notification_on 0
settings put global assisted_gps_enabled 0
settings put secure location_providers_allowed -gps
settings put secure location_providers_allowed -network
settings put secure location_mode 0
settings put global bluetooth_on 0

settings put global restricted_device_performance '1, 1'
settings put global psm_network_power_saving '1, 1'
settings put global low_power_back_data_off 1
settings put global low_power_sticky 1
settings put global low_power 1

for pkg in \
  com.tencent.mm com.baidu.searchbox com.eg.android.AlipayGphone \
  com.zhiliaoapp.musically com.mobilesrepublic.sohu.launcher \
  com.samsung.hongbaoassistant com.samsung.android.app.withtv \
  com.samsung.android.oneconnect com.sec.android.app.shealth \
  com.samsung.android.scloud com.samsung.android.weather \
  com.sec.android.daemonapp com.samsung.android.voc \
  com.samsung.android.app.sreminder com.samsung.android.productsearch \
  com.samsung.android.globalroaming com.samsung.android.app.music.chn \
  com.sec.android.easyMover.Agent com.samsung.android.app.simplesharing \
  com.samsung.android.email.provider com.microsoft.office.word \
  com.microsoft.office.excel com.microsoft.office.powerpoint \
  com.android.vending
do
  cmd appops set --user 0 "$pkg" RUN_IN_BACKGROUND ignore 2>/dev/null
  am set-inactive "$pkg" true 2>/dev/null
  am force-stop "$pkg" 2>/dev/null
done
echo "Da ap dung xong toi uu giam tieu thu dien."
'@
        Invoke-AdbScript $script
    }

    "restore" {
        Write-Host "=== KHOI PHUC CAI DAT MAC DINH ===" -ForegroundColor Yellow
        $script = @'
settings put system screen_brightness_mode 1
settings put system screen_off_timeout 60000
settings put system high_brightness_mode_user_enable 1
settings put system screen_mode_automatic_setting 1
settings put global window_animation_scale 1
settings put global transition_animation_scale 1
settings put global animator_duration_scale 1

settings put system vibrate_when_ringing 1
settings put system haptic_feedback_enabled 1
settings put system sound_effects_enabled 1
settings put system lockscreen_sounds_enabled 1
settings put system dtmf_tone 1
settings put global charging_sounds_enabled 1
settings put global power_sounds_enabled 1

settings put system led_indicator_charing 1
settings put system led_indicator_low_battery 1
settings put system led_indicator_missed_event 1
settings put system led_indicator_voice_recording 1

settings put system master_motion 1
settings put system motion_engine 1
settings put system motion_overturn 1
settings put system motion_pick_up_to_call_out 1
settings put system motion_merged_mute_pause 1
settings put system screen_off_pocket 1
settings put secure double_tap_to_wake 1
settings put secure wake_gesture_enabled 1
settings put secure biometrics_auto_wakeup_enabled 1

svc data enable
settings put system nearby_scanning_enabled 1
settings put global wifi_scan_always_enabled 1
settings put global wifi_wakeup_enabled 1
settings put global wifi_networks_available_notification_on 1
settings put global assisted_gps_enabled 1
settings put secure location_providers_allowed +gps
settings put secure location_providers_allowed +network
settings put secure location_mode 3

settings put global restricted_device_performance '0, 0'
settings put global psm_network_power_saving '0, 0'
settings put global low_power_back_data_off 0
settings put global low_power_sticky 0
settings put global low_power 0

for pkg in \
  com.tencent.mm com.baidu.searchbox com.eg.android.AlipayGphone \
  com.zhiliaoapp.musically com.mobilesrepublic.sohu.launcher \
  com.samsung.hongbaoassistant com.samsung.android.app.withtv \
  com.samsung.android.oneconnect com.sec.android.app.shealth \
  com.samsung.android.scloud com.samsung.android.weather \
  com.sec.android.daemonapp com.samsung.android.voc \
  com.samsung.android.app.sreminder com.samsung.android.productsearch \
  com.samsung.android.globalroaming com.samsung.android.app.music.chn \
  com.sec.android.easyMover.Agent com.samsung.android.app.simplesharing \
  com.samsung.android.email.provider com.microsoft.office.word \
  com.microsoft.office.excel com.microsoft.office.powerpoint \
  com.android.vending
do
  cmd appops set --user 0 "$pkg" RUN_IN_BACKGROUND allow 2>/dev/null
  am set-inactive "$pkg" false 2>/dev/null
done
echo "Da khoi phuc cai dat goc."
'@
        Invoke-AdbScript $script
    }
}
