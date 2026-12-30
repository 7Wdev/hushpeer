plugins {
    id("com.android.application")
}

android {
    namespace = "dev.hushpeer.blespike"
    compileSdk = 36

    defaultConfig {
        applicationId = "dev.hushpeer.blespike"
        minSdk = 31 // the Bluetooth permissions of Android 12; L2CAP channels need 29
        targetSdk = 36
        versionCode = 1
        versionName = "0.1.0"
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_11
        targetCompatibility = JavaVersion.VERSION_11
    }
}
