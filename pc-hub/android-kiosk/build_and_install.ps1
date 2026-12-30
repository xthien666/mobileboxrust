$ErrorActionPreference = "Stop"

$sdk = "$env:LOCALAPPDATA\Android\Sdk"
$bt = "$sdk\build-tools\35.0.0"
$platformJar = "$sdk\platforms\android-36\android.jar"
$adb = "$sdk\platform-tools\adb.exe"
$root = $PSScriptRoot
$build = Join-Path $root "build"

New-Item -ItemType Directory -Force -Path "$build\classes", "$build\dex", "$build\res_flat", "$root\res\mipmap-xhdpi" | Out-Null

# 1. Generate clean 96x96 PNG launcher icon with Pillow
python -c @"
from PIL import Image, ImageDraw
img = Image.new('RGBA', (96, 96), (8, 13, 26, 255))
d = ImageDraw.Draw(img)
d.rounded_rectangle((6, 6, 90, 90), radius=20, fill=(21, 31, 50, 255), outline=(56, 189, 248, 255), width=4)
d.polygon([(48, 18), (56, 40), (78, 48), (56, 56), (48, 78), (40, 56), (18, 48), (40, 40)], fill=(192, 132, 252, 255))
d.ellipse((41, 41, 55, 55), fill=(56, 189, 248, 255))
img.save(r'$root\res\mipmap-xhdpi\ic_launcher.png')
"@

Write-Host "1. Compiling resources (aapt2)..." -ForegroundColor Cyan
& "$bt\aapt2.exe" compile --dir "$root\res" -o "$build\res.zip"
& "$bt\aapt2.exe" link -o "$build\unaligned.apk" `
  -I $platformJar `
  --manifest "$root\AndroidManifest.xml" `
  "$build\res.zip" `
  --auto-add-overlay

Write-Host "2. Compiling Java (javac)..." -ForegroundColor Cyan
Remove-Item -Recurse -Force "$build\classes\*", "$build\dex\*" -ErrorAction SilentlyContinue
& javac -source 1.8 -target 1.8 -classpath $platformJar -d "$build\classes" "$root\src\com\pchub\kiosk\MainActivity.java" "$root\src\com\pchub\kiosk\BootReceiver.java"
if ($LASTEXITCODE -ne 0) { throw "javac failed with exit code $LASTEXITCODE" }

Write-Host "3. Converting to DEX (d8)..." -ForegroundColor Cyan
$classesJar = "$build\classes.jar"
if (Test-Path $classesJar) { Remove-Item $classesJar -Force }
& jar cf $classesJar -C "$build\classes" .
if ($LASTEXITCODE -ne 0) { throw "jar packaging failed with exit code $LASTEXITCODE" }
& "$bt\d8.bat" --min-api 24 --lib $platformJar --output "$build\dex" $classesJar
if ($LASTEXITCODE -ne 0) { throw "d8 failed with exit code $LASTEXITCODE" }

Write-Host "4. Packaging classes.dex into APK..." -ForegroundColor Cyan
Add-Type -AssemblyName System.IO.Compression.FileSystem
$zip = [System.IO.Compression.ZipFile]::Open("$build\unaligned.apk", "Update")
$existing = $zip.GetEntry("classes.dex")
if ($existing) { $existing.Delete() }
[System.IO.Compression.ZipFileExtensions]::CreateEntryFromFile($zip, "$build\dex\classes.dex", "classes.dex", [System.IO.Compression.CompressionLevel]::Optimal) | Out-Null
$zip.Dispose()

Write-Host "5. Aligning & signing APK..." -ForegroundColor Cyan
$aligned = "$build\aligned.apk"
$finalApk = "$build\pc-hub-kiosk.apk"
if (Test-Path $aligned) { Remove-Item $aligned -Force }
& "$bt\zipalign.exe" -f 4 "$build\unaligned.apk" $aligned

$ks = "$env:USERPROFILE\.android\debug.keystore"
if (-not (Test-Path $ks)) {
    & keytool -genkey -v -keystore $ks -storepass android -alias androiddebugkey -keypass android -keyalg RSA -keysize 2048 -validity 10000 -dname "CN=Android Debug,O=Android,C=US"
}
& "$bt\apksigner.bat" sign --ks $ks --ks-pass pass:android --ks-key-alias androiddebugkey --key-pass pass:android --out $finalApk $aligned

Write-Host "6. Installing APK onto SM-G5700 via ADB..." -ForegroundColor Green
$adbList = (& $adb devices) -join "`n"
if ($adbList -match "\sdevice(\r|\n|$)") {
    & $adb install -r -g $finalApk
    Write-Host "BUILD & INSTALL COMPLETE: $finalApk" -ForegroundColor Green
} else {
    Write-Host "BUILD COMPLETE (no ADB device connected yet — install later): $finalApk" -ForegroundColor Yellow
}
