plugins {
    alias(libs.plugins.android.application)
    alias(libs.plugins.kotlin.compose)
    alias(libs.plugins.roborazzi)
}

// "<version name> <version code>" of a release, from scripts/android-version.sh.
// Without it (debug builds) the version says nothing.
val version = providers.environmentVariable("AITVARAS_ANDROID_VERSION").orNull?.split(" ")

android {
    namespace = "app.aitvaras.android"
    compileSdk {
        version = release(libs.versions.compileSdk.get().toInt()) { minorApiLevel = libs.versions.compileSdkMinor.get().toInt() }
    }
    defaultConfig {
        applicationId = "app.aitvaras.android"
        minSdk = libs.versions.minSdk.get().toInt()
        targetSdk = libs.versions.targetSdk.get().toInt()
        versionCode = version?.get(1)?.toInt() ?: 100
        versionName = version?.get(0) ?: "0.1.0"
        manifestPlaceholders += mapOf("updateKey" to "", "testFeed" to "")
        // The core is built for arm64 only.
        ndk { abiFilters += "arm64-v8a" }
    }
    buildTypes {
        debug { applicationIdSuffix = ".debug" }
        release {
            isMinifyEnabled = true
            proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"))
            // Left unsigned on purpose: scripts/android-sign.sh signs the finished package, so no part of a build,
            // such as a plugin, ever sees the release key or its password.
            signingConfig = null
            manifestPlaceholders["updateKey"] = providers.environmentVariable("AITVARAS_UPDATE_PUBLIC_KEY").orElse("").get()
        }
        // A release in all but its name and where it looks for updates, to try them with throwaway keys (docs/TESTING.md,
        // "Android updates"). Only this one takes a feed; scripts/android-check.sh refuses a release that has one.
        create("updateTest") {
            initWith(getByName("release"))
            matchingFallbacks += "release"
            applicationIdSuffix = ".updatetest"
            manifestPlaceholders["testFeed"] = providers.environmentVariable("AITVARAS_ANDROID_TEST_FEED").orElse("").get()
        }
    }
    buildFeatures {
        compose = true
        buildConfig = true
    }
    // Unpacked at the installation: the speech engine is a program of its own, and Android starts none from inside the package.
    packaging.jniLibs.useLegacyPackaging = true
    sourceSets["main"].kotlin.directories.add("../../../design/generated/kotlin")
    testOptions.unitTests.isIncludeAndroidResources = true
    // The states every app draws (SharedSamplesTest).
    testOptions.unitTests.all {
        val samples = rootDir.resolve("../../design/samples.json")
        it.inputs.file(samples)
        it.systemProperty("aitvaras.samples", samples.path)
        val turns = rootDir.resolve("../../design/turns.json")
        it.inputs.file(turns)
        it.systemProperty("aitvaras.turns", turns.path)
        it.inputs.property("samplesDir", providers.environmentVariable("AITVARAS_SAMPLES_DIR").orElse(""))
    }
}

dependencies {
    implementation(project(":core"))
    implementation(platform(libs.compose.bom))
    implementation(libs.compose.ui)
    implementation(libs.compose.foundation)
    implementation(libs.compose.material3)
    implementation(libs.compose.tooling.preview)
    implementation(libs.activity.compose)
    implementation(libs.lifecycle.runtime.compose)
    implementation(libs.lifecycle.process)
    implementation(libs.biometric)
    implementation(libs.camera.camera2)
    implementation(libs.camera.lifecycle)
    implementation(libs.camera.view)
    implementation(libs.zxing.core)
    debugImplementation(libs.compose.tooling)
    debugImplementation(libs.compose.test.manifest)

    testImplementation(libs.junit)
    testImplementation(libs.coroutines.test)
    testImplementation(libs.robolectric)
    testImplementation(libs.roborazzi)
    testImplementation(libs.roborazzi.compose)
    testImplementation(platform(libs.compose.bom))
    testImplementation(libs.compose.test.junit4)
}
