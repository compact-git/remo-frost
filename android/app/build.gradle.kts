import java.util.Properties

plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
}

// 版番号は Remo Frost(Host)と同じ(host/Cargo.toml)
val hostVersion: String = Regex("^version = \"(.+)\"", RegexOption.MULTILINE)
    .find(rootProject.file("../host/Cargo.toml").readText())!!.groupValues[1]
val parts = hostVersion.split(".").map { it.toInt() }

android {
    namespace = "tokyo.rider.remofrost"
    compileSdk = 35

    defaultConfig {
        applicationId = "tokyo.rider.remofrost"
        minSdk = 29
        targetSdk = 35
        versionCode = parts[0] * 10000 + parts[1] * 100 + parts[2]
        versionName = hostVersion
    }

    signingConfigs {
        create("release") {
            storeFile = rootProject.file(System.getenv("REMO_KEYSTORE") ?: "remo-frost.keystore")
            storePassword = System.getenv("REMO_KEYSTORE_PASSWORD") ?: "remofrost"
            keyAlias = "remofrost"
            keyPassword = System.getenv("REMO_KEYSTORE_PASSWORD") ?: "remofrost"
        }
    }

    buildTypes {
        release {
            isMinifyEnabled = false
            signingConfig = signingConfigs.getByName("release")
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    kotlinOptions {
        jvmTarget = "17"
    }
}
