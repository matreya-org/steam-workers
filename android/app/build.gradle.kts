plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
}

android {
    namespace = "org.steamworkers.diag"
    compileSdk = 35

    defaultConfig {
        applicationId = "org.steamworkers.app"
        minSdk = 26
        targetSdk = 35
        // versionCode растёт с каждой сборкой в CI (номер запуска), иначе обновление поверх не встанет
        versionCode = (System.getenv("SW_VERSION_CODE") ?: "1").toInt()
        versionName = System.getenv("SW_VERSION_NAME") ?: "0.1.0-dev"
        ndk { abiFilters += listOf("arm64-v8a") }
    }

    // Ключ подписи приходит только из окружения CI (секреты репозитория); в файлах его нет.
    val keystorePath = System.getenv("SW_KEYSTORE")
    signingConfigs {
        if (keystorePath != null) {
            create("release") {
                storeFile = file(keystorePath)
                storePassword = System.getenv("SW_KEYSTORE_PASSWORD")
                keyAlias = "steamworkers"
                keyPassword = System.getenv("SW_KEYSTORE_PASSWORD")
            }
        }
    }

    buildTypes {
        debug { isMinifyEnabled = false }
        release {
            isMinifyEnabled = false
            if (keystorePath != null) signingConfig = signingConfigs.getByName("release")
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    kotlinOptions { jvmTarget = "17" }
    // CI запускает lintRelease: вызовы новее minSdk без проверки версии роняют приложение на старом Android
    lint {
        checkOnly += "NewApi"
        abortOnError = true
    }
    // роутер и Bun лежат как .so и запускаются программами из nativeLibraryDir: их надо распаковывать на диск
    packaging { jniLibs { useLegacyPackaging = true } }
}
