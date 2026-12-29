plugins {
    id("com.android.library")
    // `android.builtInKotlin=false` (gradle.properties).
    id("org.jetbrains.kotlin.android")
}

android {
    namespace = "com.oblivioustech.haven.background_sends"
    compileSdk = 36

    defaultConfig {
        minSdk = 24
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
}

kotlin {
    compilerOptions {
        jvmTarget = org.jetbrains.kotlin.gradle.dsl.JvmTarget.JVM_17
    }
}
