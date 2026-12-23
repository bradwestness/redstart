import groovy.json.JsonOutput
import groovy.json.JsonSlurper
import java.util.Properties
import java.io.File

plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.plugin.compose")
    id("io.gitlab.arturbosch.detekt")
}

detekt {
    buildUponDefaultConfig = false
    allRules = false
    config.setFrom(files("$rootDir/detekt.yml"))
    baseline = file("detekt-baseline.xml")
    source.setFrom(files("src/main/java/cc/westness/redstart"))
}

android {
    namespace = "cc.westness.redstart"
    compileSdk {
        version = release(37) {
            minorApiLevel = 2
        }
    }

    val rawVersionCode = (findProperty("redstartVersionCode") as String?)
        ?: System.getenv("REDSTART_VERSION_CODE")
    val resolvedVersionCode = if (!rawVersionCode.isNullOrBlank()) {
        rawVersionCode.trim().toIntOrNull()?.takeIf { it > 0 }
            ?: throw GradleException("redstartVersionCode / REDSTART_VERSION_CODE must be a positive integer, got '$rawVersionCode'")
    } else {
        2
    }
    val rawVersionName = (findProperty("redstartVersionName") as String?)
        ?: System.getenv("REDSTART_VERSION_NAME")
    val resolvedVersionName = if (!rawVersionName.isNullOrBlank()) {
        rawVersionName.trim()
    } else {
        "0.10.1"
    }

    defaultConfig {
        applicationId = "cc.westness.redstart"
        minSdk = 28
        targetSdk = 36
        versionCode = resolvedVersionCode
        versionName = resolvedVersionName
        ndk {
            abiFilters += listOf("arm64-v8a", "x86_64")
        }
    }

    val keystoreProps = Properties().apply {
        val propsFile = rootProject.file("keystore.properties")
        if (propsFile.exists()) {
            propsFile.inputStream().use { load(it) }
        }
    }
    val releaseStorePath = keystoreProps.getProperty("storeFile")
        ?: System.getenv("REDSTART_KEYSTORE_PATH")
    val releaseStorePassword = keystoreProps.getProperty("storePassword")
        ?: System.getenv("REDSTART_KEYSTORE_PASSWORD")
    val releaseKeyAlias = keystoreProps.getProperty("keyAlias")
        ?: System.getenv("REDSTART_KEY_ALIAS")
    val releaseKeyPassword = keystoreProps.getProperty("keyPassword")
        ?: System.getenv("REDSTART_KEY_PASSWORD")
    val hasReleaseSigning = !releaseStorePath.isNullOrBlank() &&
        !releaseStorePassword.isNullOrBlank() &&
        !releaseKeyAlias.isNullOrBlank() &&
        !releaseKeyPassword.isNullOrBlank()
    val requireReleaseSigning = ((findProperty("redstartRequireSigning") as String?)
        ?: System.getenv("REDSTART_REQUIRE_SIGNING"))
        .equals("true", ignoreCase = true)

    if (requireReleaseSigning) {
        if (!hasReleaseSigning) {
            throw GradleException(
                "Release signing was required (redstartRequireSigning=true), but keystore credentials are incomplete."
            )
        }
        val resolvedStoreFile = rootProject.file(releaseStorePath!!)
        if (!resolvedStoreFile.isFile) {
            throw GradleException(
                "Release signing keystore file not found at: ${resolvedStoreFile.absolutePath}"
            )
        }
    }

    signingConfigs {
        if (hasReleaseSigning) {
            create("release") {
                storeFile = rootProject.file(releaseStorePath!!)
                storePassword = releaseStorePassword
                keyAlias = releaseKeyAlias
                keyPassword = releaseKeyPassword
            }
        }
    }

    buildTypes {
        debug {
            applicationIdSuffix = ".debug"
            versionNameSuffix = "-dev"
            resValue("string", "app_name", "Redstart Dev")
            resValue("string", "qs_voice_tile_label", "Redstart Dev Voice")
        }
        release {
            resValue("string", "app_name", "Redstart")
            resValue("string", "qs_voice_tile_label", "Redstart Voice")
            isMinifyEnabled = true
            isShrinkResources = true
            ndk {
                debugSymbolLevel = "SYMBOL_TABLE"
            }
            proguardFiles(
                getDefaultProguardFile("proguard-android-optimize.txt"),
                "proguard-rules.pro",
            )
            if (hasReleaseSigning) {
                signingConfig = signingConfigs.getByName("release")
            }
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    buildFeatures {
        compose = true
        buildConfig = true
        resValues = true
    }

    testOptions {
        unitTests {
            isIncludeAndroidResources = true
            isReturnDefaultValues = true
            all { test ->
                val targetDir = rootProject.file("../target")
                val jnaPaths = listOf("release", "debug")
                    .map { targetDir.resolve(it).absolutePath }
                    .joinToString(File.pathSeparator)
                test.systemProperty("jna.library.path", jnaPaths)
            }
        }
    }

    sourceSets["main"].assets.directories.add(
        layout.buildDirectory.dir("generated/ossLicenses/assets").get().asFile.absolutePath,
    )
}

tasks.withType<org.jetbrains.kotlin.gradle.tasks.KotlinCompile>().configureEach {
    compilerOptions {
        jvmTarget.set(org.jetbrains.kotlin.gradle.dsl.JvmTarget.JVM_17)
        allWarningsAsErrors.set(true)
        freeCompilerArgs.add("-Xreturn-value-checker=disable")
    }
}

val generateOssLicenses = tasks.register("generateOssLicenses") {
    val outDir = layout.buildDirectory.dir("generated/ossLicenses/assets")
    val cargoLockFile = rootProject.file("../Cargo.lock")
    val repoRoot = rootProject.file("..")
    inputs.file(cargoLockFile).optional()
    outputs.dir(outDir)

    doLast {
        val targetDir = outDir.get().asFile
        targetDir.mkdirs()

        // 1. Collect Rust crates via `cargo metadata` (falls back to Cargo.lock if cargo isn't on PATH).
        val rustEntries = mutableListOf<Map<String, String>>()
        val metadataJson = runCatching {
            val proc = ProcessBuilder("cargo", "metadata", "--format-version", "1")
                .directory(repoRoot)
                .redirectErrorStream(false)
                .start()
            val text = proc.inputStream.bufferedReader().readText()
            if (proc.waitFor() == 0 && text.isNotBlank()) text else null
        }.getOrNull()

        if (metadataJson != null) {
            @Suppress("UNCHECKED_CAST")
            val parsed = JsonSlurper().parseText(metadataJson) as Map<String, Any?>
            @Suppress("UNCHECKED_CAST")
            val pkgs = parsed["packages"] as? List<Map<String, Any?>> ?: emptyList()
            val seen = mutableSetOf<String>()
            for (pkg in pkgs) {
                val name = pkg["name"]?.toString() ?: continue
                if (name.startsWith("redstart-")) continue
                val version = pkg["version"]?.toString().orEmpty()
                val key = "$name@$version"
                if (!seen.add(key)) continue
                val license = pkg["license"]?.toString()?.takeIf { it.isNotBlank() } ?: "See crate metadata"
                val repo = pkg["repository"]?.toString().orEmpty()
                rustEntries += mapOf(
                    "name" to name,
                    "version" to version,
                    "license" to license,
                    "url" to repo,
                )
            }
        } else if (cargoLockFile.exists()) {
            val regex = Regex("""\[\[package]]\s+name = "([^"]+)"\s+version = "([^"]+)"""")
            for (m in regex.findAll(cargoLockFile.readText())) {
                val name = m.groupValues[1]
                if (name.startsWith("redstart-")) continue
                rustEntries += mapOf(
                    "name" to name,
                    "version" to m.groupValues[2],
                    "license" to "See crates.io",
                    "url" to "https://crates.io/crates/$name",
                )
            }
        }
        rustEntries.sortBy { it["name"]?.lowercase() }

        // 2. Collect resolved Android runtime dependencies from Gradle.
        val androidEntries = mutableListOf<Map<String, String>>()
        val seenAndroid = mutableSetOf<String>()
        val runtimeCfg = configurations.findByName("releaseRuntimeClasspath")
            ?: configurations.findByName("debugRuntimeClasspath")
        runtimeCfg?.resolvedConfiguration?.resolvedArtifacts?.forEach { artifact ->
            val id = artifact.moduleVersion.id
            val coord = "${id.group}:${id.name}"
            if (!seenAndroid.add("$coord@${id.version}")) return@forEach
            val license = when {
                id.group.startsWith("androidx.") || id.group.startsWith("com.google.android") -> "Apache-2.0"
                id.group.startsWith("org.jetbrains.kotlin") -> "Apache-2.0"
                id.group == "com.caverock" -> "Apache-2.0"
                id.group == "net.java.dev.jna" -> "LGPL-2.1 OR Apache-2.0"
                else -> "Open Source"
            }
            androidEntries += mapOf(
                "name" to coord,
                "version" to id.version,
                "license" to license,
                "url" to "",
            )
        }
        androidEntries += mapOf(
            "name" to "Google Material Design Sound Resources",
            "version" to "CC-BY 4.0",
            "license" to "CC-BY 4.0 (© Google — Hands-Free Mode audio cues)",
            "url" to "https://m2.material.io/design/sound/sound-resources.html",
        )
        androidEntries.sortBy { it["name"]?.lowercase() }

        val payload = mapOf(
            "rust" to rustEntries,
            "android" to androidEntries,
        )
        targetDir.resolve("oss_licenses.json").writeText(JsonOutput.toJson(payload))
    }
}

tasks.named("preBuild") {
    dependsOn(generateOssLicenses)
}

dependencies {
    val composeBom = platform("androidx.compose:compose-bom:2026.12.00")
    implementation(composeBom)
    implementation("androidx.activity:activity-compose:1.13.0")
    implementation("androidx.compose.material3:material3")
    implementation("androidx.compose.material:material-icons-extended")
    implementation("androidx.compose.ui:ui")
    implementation("androidx.compose.ui:ui-tooling-preview")
    implementation("androidx.lifecycle:lifecycle-viewmodel-compose:2.11.1")
    implementation("org.jetbrains.kotlinx:kotlinx-coroutines-android:1.11.0")
    implementation("com.google.android.gms:play-services-code-scanner:16.1.0")
    implementation("com.google.android.gms:play-services-mlkit-document-scanner:16.0.0")
    implementation("com.google.mlkit:text-recognition:16.0.1")
    implementation("com.caverock:androidsvg-aar:1.4")
    implementation("net.java.dev.jna:jna:5.19.1@aar")

    testImplementation(composeBom)
    testImplementation("net.java.dev.jna:jna:5.19.1")
    testImplementation("junit:junit:4.13.2")
    testImplementation("org.robolectric:robolectric:4.18.1")
    testImplementation("androidx.compose.ui:ui-test-junit4")
    testImplementation("org.jetbrains.kotlinx:kotlinx-coroutines-test:1.11.0")
    debugImplementation("androidx.compose.ui:ui-test-manifest")
}
