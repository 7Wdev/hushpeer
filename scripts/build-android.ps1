Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

. "$PSScriptRoot\env.ps1"
Set-Location (Split-Path $PSScriptRoot -Parent)

cargo ndk -t arm64-v8a -P 31 -o android/app/src/main/jniLibs build --release -p hushpeer-mobile
$so = Get-Item "android\app\src\main\jniLibs\arm64-v8a\libhushpeer_mobile.so"
"{0:N2} MB ({1:N0} bytes) -> {2}" -f ($so.Length / 1MB), $so.Length, $so.FullName

Push-Location "android"
try {
    .\gradlew.bat assembleRelease
    $apk = Get-ChildItem "app\build\outputs\apk\release\*.apk" | Select-Object -First 1
    if ($apk) {
        "{0:N2} MB ({1:N0} bytes) -> {2}" -f ($apk.Length / 1MB), $apk.Length, $apk.FullName
    }
} finally {
    Pop-Location
}
