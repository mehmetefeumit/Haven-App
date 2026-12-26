allprojects {
    repositories {
        // Google's Central mirror, asked first for Robolectric (test-only): one
        // of its jars is 165 MB, and Central refuses it with a 429, which, unlike
        // a 404, never reaches the repositories after it.
        maven("https://maven-central.storage-download.googleapis.com/maven2/") {
            content { includeGroup("org.robolectric") }
        }
        google()
        mavenCentral()
        // Last resort for a 404 from Central; see settings.gradle.kts.
        maven("https://maven-central.storage-download.googleapis.com/maven2/")
    }
}

val newBuildDir: Directory =
    rootProject.layout.buildDirectory
        .dir("../../build")
        .get()
rootProject.layout.buildDirectory.value(newBuildDir)

subprojects {
    val newSubprojectBuildDir: Directory = newBuildDir.dir(project.name)
    project.layout.buildDirectory.value(newSubprojectBuildDir)
}
subprojects {
    project.evaluationDependsOn(":app")
}

tasks.register<Delete>("clean") {
    delete(rootProject.layout.buildDirectory)
}
