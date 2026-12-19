// T18: isolated instrumentation package for the Android template vault. It consumes only the
// classes of the shipped AAR (extracted by run-avd.sh into target/storage-test/libs) and a
// harness-feature native library built into target/storage-test/jniLibs. Nothing generated is
// stored in the source tree, and the AAR never contains the harness.
plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
}

val stagingRoot = rootDir.resolve("../target/storage-test")

layout.buildDirectory.set(stagingRoot.resolve("gradle-build"))

android {
    namespace = "com.vultus.storagetest"
    compileSdk = 35
    buildToolsVersion = "35.0.0"

    defaultConfig {
        applicationId = "com.vultus.storagetest"
        minSdk = 24
        targetSdk = 35
        versionCode = 1
        versionName = "0.0.0"
    }

    sourceSets {
        getByName("main") {
            jniLibs.srcDirs(stagingRoot.resolve("jniLibs"))
        }
    }

    buildTypes {
        debug { isMinifyEnabled = false }
        release { isMinifyEnabled = false }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    kotlinOptions {
        jvmTarget = "17"
    }

    packaging {
        jniLibs { useLegacyPackaging = false }
    }
}

dependencies {
    implementation(files(stagingRoot.resolve("libs/vultus-sdk-classes.jar")))
    implementation("org.jetbrains.kotlin:kotlin-stdlib:2.0.21")
}
