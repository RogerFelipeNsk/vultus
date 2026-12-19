import java.security.MessageDigest

plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
}

val expectedBlazeFaceSizeBytes = 425_659L
val expectedBlazeFaceSha256Hex =
    "2d83bf713a7bf67b1d8d65b3d4eb297a4f1029bce51cf0d9f7723046648f10a7"
val provisionedModelFile = project.file("ProvisionedModels/blaze_face_short_range.onnx")
val generatedModelAssetsDir = layout.buildDirectory.dir("generated/vultusModelAssets")

val syncProvisionedModel by tasks.registering {
    // Always evaluate source state so deleted or tampered models are never reused silently.
    outputs.upToDateWhen { false }

    doLast {
        val outDir = generatedModelAssetsDir.get().asFile
        val stagedFile = File(outDir, "blaze_face_short_range.onnx")
        if (stagedFile.exists()) {
            stagedFile.delete()
        }

        if (!provisionedModelFile.exists()) {
            logger.warn(
                "Vultus: modelo BlazeFace ausente em ${provisionedModelFile.name}; " +
                    "APK será gerado sem pesos (demo iniciará em MODEL_ERROR). " +
                    "Execute `bash android/scripts/provision-model.sh` para provisionar.",
            )
            return@doLast
        }

        val actualSize = provisionedModelFile.length()
        if (actualSize != expectedBlazeFaceSizeBytes) {
            throw GradleException(
                "Modelo BlazeFace inválido em ${provisionedModelFile.name}: " +
                    "tamanho esperado $expectedBlazeFaceSizeBytes B, obtido $actualSize B.",
            )
        }

        val md = MessageDigest.getInstance("SHA-256")
        provisionedModelFile.inputStream().use { input ->
            val buf = ByteArray(16 * 1024)
            while (true) {
                val n = input.read(buf)
                if (n <= 0) break
                md.update(buf, 0, n)
            }
        }
        val actualSha = md.digest().joinToString("") { b -> "%02x".format(b) }
        if (actualSha != expectedBlazeFaceSha256Hex) {
            throw GradleException(
                "SHA-256 divergente em ${provisionedModelFile.name}: " +
                    "esperado $expectedBlazeFaceSha256Hex, obtido $actualSha.",
            )
        }

        outDir.mkdirs()
        val tmpFile = File(outDir, "blaze_face_short_range.onnx.tmp")
        provisionedModelFile.copyTo(tmpFile, overwrite = true)
        if (!tmpFile.renameTo(stagedFile)) {
            tmpFile.delete()
            throw GradleException("Falha ao preparar ativo BlazeFace em ${stagedFile.name}.")
        }
    }
}

android {
    namespace = "com.vultus.demo"
    compileSdk = 35
    buildToolsVersion = "35.0.0"

    defaultConfig {
        applicationId = "com.vultus.demo"
        minSdk = 24
        targetSdk = 35
        versionCode = 1
        versionName = "0.0.0"
        // T16: instrumented checks use only the platform runner (no Maven test dependency).
        // These libraries are linked into the test APK only, never required by the app.
        testInstrumentationRunner = "android.test.InstrumentationTestRunner"
    }

    useLibrary("android.test.runner")
    useLibrary("android.test.base")

    sourceSets {
        getByName("main") {
            assets.srcDir(generatedModelAssetsDir)
        }
    }

    buildTypes {
        debug {
            isMinifyEnabled = false
        }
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

    packaging {
        jniLibs {
            useLegacyPackaging = false
        }
    }
}

tasks.configureEach {
    if (name == "preBuild" || (name.startsWith("merge") && name.endsWith("Assets"))) {
        dependsOn(syncProvisionedModel)
    }
}

dependencies {
    implementation(files("../vultus-sdk/build/outputs/aar/vultus-sdk-release.aar"))
    implementation("org.jetbrains.kotlin:kotlin-stdlib:2.0.21")

    implementation("androidx.camera:camera-core:1.5.3")
    implementation("androidx.camera:camera-camera2:1.5.3")
    implementation("androidx.camera:camera-lifecycle:1.5.3")
    implementation("androidx.camera:camera-view:1.5.3")

    implementation("androidx.activity:activity-ktx:1.10.1")
    implementation("androidx.core:core-ktx:1.15.0")
    implementation("androidx.lifecycle:lifecycle-runtime-ktx:2.8.7")

    testImplementation("junit:junit:4.13.2")
}
