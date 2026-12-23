// The Rust core: its generated Kotlin bindings and the shared library that
// scripts/core-android.sh puts into src/main/jniLibs.
plugins {
    alias(libs.plugins.android.library)
}

android {
    namespace = "app.aitvaras.core"
    compileSdk {
        version = release(libs.versions.compileSdk.get().toInt()) { minorApiLevel = libs.versions.compileSdkMinor.get().toInt() }
    }
    defaultConfig {
        minSdk = libs.versions.minSdk.get().toInt()
        consumerProguardFiles("consumer-rules.pro")
    }
    // The generated code isn't ours to clean up.
    lint { ignoreWarnings = true }
}

dependencies {
    api(libs.coroutines.android)
    implementation(libs.jna) { artifact { type = "aar" } }
}
