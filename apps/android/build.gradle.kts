plugins {
    alias(libs.plugins.android.application) apply false
    alias(libs.plugins.android.library) apply false
    alias(libs.plugins.kotlin.compose) apply false
    alias(libs.plugins.roborazzi) apply false
}

// AITVARAS_ANDROID_BUILD_DIR moves all build output, for example to an
// external drive.
providers.environmentVariable("AITVARAS_ANDROID_BUILD_DIR").orNull?.let { root ->
    allprojects {
        layout.buildDirectory = file(root).resolve(if (path == ":") "root" else name)
    }
}
