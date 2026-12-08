# Environment setup for Hushpeer builds on Windows
$env:PATH = "$env:USERPROFILE\.cargo\bin;$env:LOCALAPPDATA\Android\Sdk\cmake\4.1.2\bin;" + $env:PATH
$env:ANDROID_HOME = "$env:LOCALAPPDATA\Android\Sdk"
$env:ANDROID_SDK_ROOT = $env:ANDROID_HOME
$env:ANDROID_NDK_HOME = "$env:LOCALAPPDATA\Android\Sdk\ndk\28.2.13676358"
$env:JAVA_HOME = "C:\Program Files\Android\Android Studio\jbr"
