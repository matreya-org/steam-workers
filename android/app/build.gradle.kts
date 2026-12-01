plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
}

android {
    namespace = "org.steamworkers.diag"
    compileSdk = 35

    defaultConfig {
        applicationId = "org.steamworkers.diag"
        minSdk = 26
        targetSdk = 35
        versionCode = 1
        versionName = "0.0.1-diag"
        ndk { abiFilters += listOf("arm64-v8a") }
    }

    buildTypes {
        debug { isMinifyEnabled = false }
        release { isMinifyEnabled = false }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    kotlinOptions { jvmTarget = "17" }
    // извлекать .so на диск нужно, чтобы проверить запуск бинарника из nativeLibraryDir
    packaging { jniLibs { useLegacyPackaging = true } }
}
