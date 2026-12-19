plugins {
    id("com.android.library")
    id("org.jetbrains.kotlin.android")
}

android {
    // Provisional namespace for PoC (T08 Q5).
    namespace = "com.vultus.sdk"
    compileSdk = 35
    buildToolsVersion = "35.0.0"

    defaultConfig {
        // Provisional minSdk for PoC (T08 Q5, REQ-PLT-003).
        minSdk = 24
        consumerProguardFiles("consumer-rules.pro")
    }

    buildTypes {
        release {
            isMinifyEnabled = false
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    kotlinOptions {
        jvmTarget = "17"
    }

    sourceSets {
        getByName("main") {
            jniLibs.srcDirs("src/main/jniLibs")
        }
    }

    packaging {
        jniLibs {
            useLegacyPackaging = false
        }
    }
}

dependencies {
    implementation("org.jetbrains.kotlin:kotlin-stdlib:2.0.21")
}
