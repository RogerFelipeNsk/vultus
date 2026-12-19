pluginManagement {
    repositories {
        google()
        mavenCentral()
        gradlePluginPortal()
    }
}

dependencyResolutionManagement {
    repositoriesMode.set(RepositoriesMode.FAIL_ON_PROJECT_REPOS)
    repositories {
        google()
        mavenCentral()
    }
}

rootProject.name = "vultus-android"
include(":vultus-sdk")
if (file("vultus-sdk/build/outputs/aar/vultus-sdk-release.aar").exists() ||
    gradle.startParameter.taskNames.any { it.contains("consumer-sample") }
) {
    include(":consumer-sample")
}
if (file("vultus-sdk/build/outputs/aar/vultus-sdk-release.aar").exists() ||
    gradle.startParameter.taskNames.any { it.contains("demo") }
) {
    include(":demo")
}
if (file("../target/storage-test/libs/vultus-sdk-classes.jar").exists() ||
    gradle.startParameter.taskNames.any { it.contains("storage-test") }
) {
    include(":storage-test")
}
