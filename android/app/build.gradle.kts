plugins {
    alias(libs.plugins.android.application)
    alias(libs.plugins.kotlin.compose)
}

val appVersion = "0.5.0"

val appVersionCode: Int = run {
    val m = requireNotNull(Regex("""(\d+)\.(\d+)\.(\d+)(?:-rc\.(\d+))?""").matchEntire(appVersion)) {
        "appVersion must be X.Y.Z or X.Y.Z-rc.N, got $appVersion"
    }
    val (major, minor, patch, rc) = m.destructured
    val suffix = if (rc.isEmpty()) 99 else rc.toInt()
    require(minor.toInt() <= 99 && patch.toInt() <= 99 && (rc.isEmpty() || suffix in 1..98)) {
        "appVersion $appVersion is out of range for versionCode: minor and patch go up to 99, rc.N from 1 to 98"
    }
    major.toInt() * 1_000_000 + minor.toInt() * 10_000 + patch.toInt() * 100 + suffix
}

fun setting(prop: String, env: String): String? =
    (findProperty(prop) as String?)?.takeIf { it.isNotBlank() }
        ?: System.getenv(env)?.takeIf { it.isNotBlank() }

val defaultServer = setting("airhand.server", "AIRHAND_SERVER") ?: "airhand.rw2.cc:4433"
val defaultFingerprint = setting("airhand.serverFp", "AIRHAND_SERVER_FP") ?: ""
run {
    val hexDigits = "0123456789abcdef"
    val ok = defaultFingerprint.all { it.isWhitespace() || it == ':' || it.lowercaseChar() in hexDigits }
    val digits = defaultFingerprint.count { it.lowercaseChar() in hexDigits }
    require(ok && (digits == 0 || digits == 64)) {
        "AIRHAND_SERVER_FP must be the 64 hex digit fingerprint printed in the server log (`:` and spaces are allowed)"
    }
}

val updateRepo = setting("airhand.updateRepo", "AIRHAND_UPDATE_REPO")?.trim() ?: ""
require(updateRepo.isEmpty() || Regex("""[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+""").matches(updateRepo)) {
    "AIRHAND_UPDATE_REPO must be a GitHub repository like sqlpxc/airhand, got $updateRepo"
}

val rustAbis = (setting("airhand.abis", "AIRHAND_ABIS") ?: "arm64-v8a,armeabi-v7a,x86_64")
    .split(',').map { it.trim() }.filter { it.isNotEmpty() }

val keystore = setting("airhand.keystore", "AIRHAND_KEYSTORE")?.let { file(it) }
val prebuiltJniLibs = setting("airhand.prebuiltJniLibs", "AIRHAND_PREBUILT_JNI_LIBS")?.let { file(it) }

android {
    namespace = "app.airhand.android"
    compileSdk = 35
    ndkVersion = "27.2.12479018"

    defaultConfig {
        applicationId = "app.airhandplus.android"
        minSdk = 24
        targetSdk = 35
        versionCode = appVersionCode
        versionName = appVersion
        buildConfigField("String", "DEFAULT_SERVER", "\"${defaultServer.replace("\"", "")}\"")
        buildConfigField("String", "DEFAULT_SERVER_FP", "\"${defaultFingerprint.trim()}\"")
        buildConfigField("String", "UPDATE_REPO", "\"$updateRepo\"")
        ndk { abiFilters += rustAbis }
    }

    signingConfigs {
        if (keystore != null) {
            create("release") {
                storeFile = keystore
                storePassword = setting("airhand.keystorePassword", "AIRHAND_KEYSTORE_PASSWORD")
                keyAlias = setting("airhand.keyAlias", "AIRHAND_KEY_ALIAS")
                keyPassword = setting("airhand.keyPassword", "AIRHAND_KEY_PASSWORD")
                    ?: setting("airhand.keystorePassword", "AIRHAND_KEYSTORE_PASSWORD")
            }
        }
    }

    buildTypes {
        release {
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"), "proguard-rules.pro")
            signingConfig = signingConfigs.findByName("release") ?: signingConfigs.getByName("debug")
        }
        debug {
            applicationIdSuffix = ".debug"
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    buildFeatures {
        compose = true
        buildConfig = true
    }
    // 应用内可以离线切换语言，即使从 App Bundle 安装也要带上完整的中英文资源。
    bundle {
        language { enableSplit = false }
    }
    if (prebuiltJniLibs != null) {
        sourceSets["main"].jniLibs.directories.add(prebuiltJniLibs.absolutePath)
    }
    packaging {
        resources.excludes += "/META-INF/{AL2.0,LGPL2.1}"
        jniLibs.useLegacyPackaging = true
    }
    lint {
        checkReleaseBuilds = true
        abortOnError = true
        fatal += "NewApi"
    }
    testOptions {
        unitTests.isReturnDefaultValues = true
        unitTests.all { test ->
            val repo = rootProject.projectDir.parentFile
            test.systemProperty("airhand.repo", repo.absolutePath)
            test.inputs.files(
                repo.resolve("crates/airhand-link/src/problem.rs"),
                repo.resolve("crates/airhand-link/src/controller/session.rs"),
                repo.resolve("crates/airhand-proto/src/session.rs"),
            ).withPropertyName("rustMessageEnums").withPathSensitivity(PathSensitivity.RELATIVE)
            test.inputs.file(repo.resolve("crates/airhand-link/tests/protocol.json"))
                .withPropertyName("protocolFixture").withPathSensitivity(PathSensitivity.RELATIVE)
            test.inputs.files(fileTree("src/main/res") { include("values*/strings.xml") })
                .withPropertyName("strings").withPathSensitivity(PathSensitivity.RELATIVE)
            test.inputs.file("src/main/res/xml/locales_config.xml")
                .withPropertyName("localesConfig").withPathSensitivity(PathSensitivity.RELATIVE)
        }
    }
}

base {
    archivesName.set("AirhandPlus-$appVersion")
}

abstract class CargoNdk : Exec() {
    @get:OutputDirectory abstract val jniLibs: DirectoryProperty
}

val cargoBuild = tasks.register<CargoNdk>("cargoBuild") {
    description = "Builds the Rust core (android/native) for $rustAbis with cargo-ndk"
    group = "build"
    val nativeDir = rootProject.file("native")
    jniLibs.set(layout.buildDirectory.dir("rustJniLibs"))
    workingDir = nativeDir
    inputs.dir(nativeDir.resolve("src"))
    inputs.files(nativeDir.resolve("Cargo.toml"), nativeDir.resolve("Cargo.lock"))
    inputs.dir(rootProject.file("../crates"))
    inputs.property("abis", rustAbis)
    val ndkDirectory = androidComponents.sdkComponents.ndkDirectory
    inputs.property("ndkVersion", android.ndkVersion!!)
    doFirst {
        val ndkPath = ndkDirectory.get().asFile.absolutePath
        environment("ANDROID_NDK_HOME", ndkPath)
        environment("ANDROID_NDK_ROOT", ndkPath)
    }
    val args = mutableListOf("cargo", "ndk")
    rustAbis.forEach { args += listOf("-t", it) }
    args += listOf("--platform", "24", "-o", jniLibs.get().asFile.absolutePath, "build", "--release")
    commandLine(args)
}

abstract class SyncTerminalAssets : Sync() {
    @get:OutputDirectory abstract val assetsDir: DirectoryProperty
}

val terminalAssets = tasks.register<SyncTerminalAssets>("terminalAssets") {
    description = "Copies the remote terminal page (client/mobile-terminal) and xterm.js into the app's assets"
    group = "build"
    val client = rootProject.file("../client")
    val xterm = client.resolve("node_modules/@xterm")
    val required = listOf(
        xterm.resolve("xterm/lib/xterm.js"),
        xterm.resolve("xterm/css/xterm.css"),
        xterm.resolve("addon-unicode11/lib/addon-unicode11.js"),
    )
    assetsDir.set(layout.buildDirectory.dir("generated/terminalAssets"))
    into(assetsDir)
    into("terminal") {
        from(client.resolve("mobile-terminal")) { include("*.html", "*.js") }
        from(required)
    }
    filesMatching("**/*.js") { filter { line -> if (line.startsWith("//# sourceMappingURL=")) "" else line } }
    doFirst {
        val missing = required.filter { !it.isFile }
        if (missing.isNotEmpty()) {
            throw GradleException(
                "The remote terminal page needs xterm.js from client/node_modules: run `npm ci` in client/ first (missing ${missing.joinToString()})",
            )
        }
    }
}

androidComponents.onVariants { variant ->
    if (prebuiltJniLibs == null) {
        variant.sources.jniLibs?.addGeneratedSourceDirectory(cargoBuild, CargoNdk::jniLibs)
    }
    variant.sources.assets?.addGeneratedSourceDirectory(terminalAssets, SyncTerminalAssets::assetsDir)
}

dependencies {
    implementation(libs.androidx.core.ktx)
    implementation(libs.androidx.activity.compose)
    implementation(libs.androidx.lifecycle.runtime.compose)
    implementation(libs.androidx.lifecycle.process)
    implementation(platform(libs.androidx.compose.bom))
    implementation(libs.androidx.compose.ui)
    implementation(libs.androidx.compose.ui.tooling.preview)
    implementation(libs.androidx.compose.material3)
    implementation(libs.androidx.compose.material.icons)
    debugImplementation(libs.androidx.compose.ui.tooling)

    testImplementation(libs.junit)
    testImplementation(libs.json)
}
