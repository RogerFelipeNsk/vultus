use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::bench_runtime::TempDirGuard;
use crate::budgets::{BudgetsFile, load_and_validate_budgets};
use crate::gates::GateCtx;

const REQUIRED_TARGETS: &[(&str, &str)] = &[
    ("aarch64-linux-android", "arm64-v8a"),
    ("armv7-linux-androideabi", "armeabi-v7a"),
];

/// `kotlinc` version required by the host JVM/JNI proofs (`android/jvm-jni-test/*.sh`).
pub const KOTLINC_PINNED: &str = "2.1.20";
const KOTLINC_URL: &str =
    "https://github.com/JetBrains/kotlin/releases/download/v2.1.20/kotlin-compiler-2.1.20.zip";
const KOTLINC_SHA256: &str = "a118197b0de55ffab2bc8d5cd03a5e39033cfb53383d6931bc761dec0784891a";
const HOST_SCRIPTS: &[&str] = &[
    "android/jvm-jni-test/run-storage.sh",
    "android/jvm-jni-test/run.sh",
];

const AAR_REL_PATH: &str = "android/vultus-sdk/build/outputs/aar/vultus-sdk-release.aar";
const SINGLE_ABI_ENVELOPE_BYTES: u64 = 30 * 1024 * 1024;

const REQUIRED_EXPORTED_SYMBOLS: &[&str] = &[
    "Java_com_vultus_sdk_VultusNative_nativeVersion",
    "Java_com_vultus_sdk_VultusNative_nativeCreateEngine",
    "Java_com_vultus_sdk_VultusNative_nativeCreateDetectorEngine",
    "Java_com_vultus_sdk_VultusNative_nativeDestroyEngine",
    "Java_com_vultus_sdk_VultusNative_nativePreprocessDirect",
    "Java_com_vultus_sdk_VultusNative_nativePreprocessBytes",
    "Java_com_vultus_sdk_VultusNative_nativeAnalyzeDirect",
    "Java_com_vultus_sdk_VultusNative_nativeAnalyzeBytes",
    "Java_com_vultus_sdk_VultusNative_nativeAutoCaptureCreate",
    "Java_com_vultus_sdk_VultusNative_nativeAutoCaptureObserve",
    "Java_com_vultus_sdk_VultusNative_nativeAutoCaptureAdvanceTime",
    "Java_com_vultus_sdk_VultusNative_nativeAutoCaptureCompleteProcessing",
    "Java_com_vultus_sdk_VultusNative_nativeAutoCaptureRecordProcessingFailure",
    "Java_com_vultus_sdk_VultusNative_nativeAutoCaptureState",
    "Java_com_vultus_sdk_VultusNative_nativeAutoCaptureClose",
    "Java_com_vultus_sdk_VultusNative_nativeAutoCaptureLiveCounts",
    "Java_com_vultus_sdk_VultusNative_nativeVaultRegister",
    "Java_com_vultus_sdk_VultusNative_nativeVaultRelease",
    "vultus_ffi_version",
    "vultus_engine_create",
    "vultus_engine_create_detector",
    "vultus_engine_destroy",
    "vultus_preprocess_frame",
    "vultus_analyze_frame",
    "vultus_error_free",
];

const FORBIDDEN_NEEDED_LIBS: &[&str] = &["libonnxruntime.so", "libc++_shared.so"];

/// Test-only markers (T18 storage harness) that must never reach the shipped native library:
/// JNI symbol prefix, Rust module/feature names and the synthetic fixture model identifiers.
const HARNESS_MARKERS: &[&str] = &[
    "Java_com_vultus_storagetest",
    "com/vultus/storagetest",
    "storage_harness",
    "android-storage-harness",
    "synthetic-embedder",
    "synthetic-quality",
];

/// Class entries that must exist in the shipped `classes.jar` (T18 vault) and test-only classes
/// that must not.
const REQUIRED_VAULT_CLASSES: &[&str] = &[
    "com/vultus/sdk/storage/AndroidTemplateVault.class",
    "com/vultus/sdk/storage/AndroidKeyStoreProvider.class",
    "com/vultus/sdk/storage/VaultFacade.class",
];
const FORBIDDEN_CLASS_MARKERS: &[&str] = &[
    "storagetest",
    "JceKeyProvider",
    "NioFileOps",
    "Harness",
    "StorageInstrumentation",
];

#[derive(Debug, Clone)]
pub struct AndroidEnv {
    pub sdk_root: PathBuf,
    pub ndk_root: PathBuf,
    pub toolchain_bin: PathBuf,
    pub java_home: Option<PathBuf>,
}

#[derive(Debug, Clone)]
pub struct ZipEntryMeta {
    pub name: String,
    pub compressed_size: u64,
    pub uncompressed_size: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ElfHeaderInfo {
    pub ei_class: u8,
    pub e_machine: u16,
}

#[derive(Debug, Clone)]
pub struct AbiSizeMetrics {
    pub abi: String,
    pub compressed_bytes: u64,
    pub uncompressed_bytes: u64,
    pub elf: ElfHeaderInfo,
}

#[derive(Debug, Clone)]
pub struct AarInspectionReport {
    pub aar_bytes: u64,
    pub arm64: AbiSizeMetrics,
    pub armv7: AbiSizeMetrics,
    pub bindings_compressed_bytes: u64,
    pub bindings_uncompressed_bytes: u64,
    pub classes_jar_compressed_bytes: u64,
    pub classes_jar_uncompressed_bytes: u64,
}

/// Gate entrypoint registered in `GATES` (`in_ci: false`).
pub fn run_android_gate(ctx: &GateCtx) -> Result<(), String> {
    run_android_full(ctx)
}

/// Executes `cargo xtask android` (`--inspect-aar` or `--selftest` or full build + verify).
pub fn run_android_cli(
    ctx: &GateCtx,
    inspect_aar: Option<&Path>,
    run_selftest: bool,
) -> Result<(), String> {
    if run_selftest {
        return run_android_selftest(ctx);
    }
    if let Some(aar_path) = inspect_aar {
        let env_opt = discover_android_env_from_host(&[]).ok();
        let readelf = env_opt.as_ref().and_then(find_llvm_readelf);
        let report = inspect_aar_file(aar_path, readelf.as_deref())?;
        print_aar_report(&report);
        let budgets = load_and_validate_budgets(&ctx.repo_root)?;
        verify_android_budgets(&budgets, &report)?;
        println!("\nAndroid AAR inspection & budgets: OK");
        return Ok(());
    }

    run_android_full(ctx)
}

fn run_android_full(ctx: &GateCtx) -> Result<(), String> {
    // Fail fast, before the long native build: the end-to-end proofs below need this compiler.
    let kotlinc = check_kotlinc()?;
    let installed_targets = list_rustup_targets()?;
    let env_vars: Vec<(String, String)> = std::env::vars().collect();
    let android_env = discover_android_env(&env_vars, &installed_targets)?;

    println!(
        "=== Vultus Android Gate (SDK={}, NDK={}) ===",
        android_env.sdk_root.display(),
        android_env.ndk_root.display()
    );

    for (triple, abi) in REQUIRED_TARGETS {
        build_ffi_for_target(&ctx.repo_root, &android_env, triple)?;
        stage_so_into_jnilibs(&ctx.repo_root, triple, abi)?;
    }

    run_gradle_task(&ctx.repo_root, &android_env, ":vultus-sdk:assembleRelease")?;
    run_gradle_task(
        &ctx.repo_root,
        &android_env,
        ":consumer-sample:assembleRelease",
    )?;

    let aar_path = ctx.repo_root.join(AAR_REL_PATH);
    let readelf = find_llvm_readelf(&android_env);
    let report = inspect_aar_file(&aar_path, readelf.as_deref())?;
    print_aar_report(&report);

    let budgets = load_and_validate_budgets(&ctx.repo_root)?;
    verify_android_budgets(&budgets, &report)?;
    println!("\nAndroid build, consumer sample, ELF & budgets: OK");

    for script in HOST_SCRIPTS {
        run_host_script(&ctx.repo_root, script, &kotlinc, &android_env)?;
    }
    println!("\nAndroid host JVM/JNI end-to-end (storage + SDK): OK");
    Ok(())
}

/// Runs one `android/jvm-jni-test` script with the pinned `kotlinc` and the discovered JDK.
fn run_host_script(
    repo_root: &Path,
    script: &str,
    kotlinc: &Path,
    env: &AndroidEnv,
) -> Result<(), String> {
    println!("\n$ bash {script}");
    let mut cmd = Command::new("bash");
    cmd.arg(script)
        .current_dir(repo_root)
        .env("KOTLINC_BIN", kotlinc);
    if let Some(java_home) = &env.java_home {
        cmd.env("JAVA_HOME", java_home);
    }
    let status = cmd
        .status()
        .map_err(|e| format!("falha ao executar `{script}`: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!(
            "prova ponta a ponta `{script}` reprovou ({status}); veja a saída acima"
        ))
    }
}

/// Locates `kotlinc` (`KOTLINC_BIN` or `PATH`) and requires exactly [`KOTLINC_PINNED`].
fn check_kotlinc() -> Result<PathBuf, String> {
    let candidate = std::env::var_os("KOTLINC_BIN")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("PATH").and_then(|paths| {
                std::env::split_paths(&paths)
                    .map(|d| d.join("kotlinc"))
                    .find(|p| p.is_file())
            })
        });
    let found = candidate.and_then(|path| {
        let out = Command::new(&path).arg("-version").output().ok()?;
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        Some((path, text))
    });
    check_kotlinc_output(found.as_ref().map(|(p, t)| (p.as_path(), t.as_str())))
}

/// Pure decision of [`check_kotlinc`]: `None` means no executable `kotlinc` was found.
pub fn check_kotlinc_output(found: Option<(&Path, &str)>) -> Result<PathBuf, String> {
    let Some((path, output)) = found else {
        return Err(format!(
            "kotlinc não encontrado (nem em KOTLINC_BIN nem no PATH). O gate Android exige kotlinc {KOTLINC_PINNED} \
             para as provas JVM/JNI: instale-o de {KOTLINC_URL} (SHA-256 {KOTLINC_SHA256}) e ponha kotlinc/bin no PATH \
             ou exporte KOTLINC_BIN."
        ));
    };
    match parse_kotlinc_version(output) {
        Some(v) if v == KOTLINC_PINNED => Ok(path.to_path_buf()),
        Some(v) => Err(format!(
            "kotlinc {v} em `{}` difere da versão exigida {KOTLINC_PINNED}. Instale {KOTLINC_PINNED} de {KOTLINC_URL} \
             (SHA-256 {KOTLINC_SHA256}) e aponte KOTLINC_BIN para ele.",
            path.display()
        )),
        None => Err(format!(
            "não consegui ler a versão de `{}` (`-version` sem `kotlinc-jvm X.Y.Z`); exigido {KOTLINC_PINNED}: {KOTLINC_URL}",
            path.display()
        )),
    }
}

/// Extracts `X.Y.Z` from `info: kotlinc-jvm X.Y.Z (JRE ...)`.
pub fn parse_kotlinc_version(output: &str) -> Option<String> {
    let rest = output.split("kotlinc-jvm ").nth(1)?;
    let version: String = rest
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .collect();
    (!version.is_empty()).then_some(version)
}

fn discover_android_env_from_host(installed_targets: &[String]) -> Result<AndroidEnv, String> {
    let env_vars: Vec<(String, String)> = std::env::vars().collect();
    let targets = if installed_targets.is_empty() {
        list_rustup_targets()?
    } else {
        installed_targets.to_vec()
    };
    discover_android_env(&env_vars, &targets)
}

/// Validates presence of Rust Android targets, Android SDK, NDK, and Gradle.
pub fn discover_android_env(
    env_vars: &[(String, String)],
    installed_targets: &[String],
) -> Result<AndroidEnv, String> {
    for (triple, abi) in REQUIRED_TARGETS {
        if !installed_targets.iter().any(|t| t == triple) {
            return Err(format!(
                "toolchain Android incompleta: target Rust `{triple}` ({abi}) ausente. \
                 Rode `rustup target add {triple}`."
            ));
        }
    }

    let get_env = |key: &str| -> Option<PathBuf> {
        env_vars
            .iter()
            .find(|(k, v)| k == key && !v.trim().is_empty())
            .map(|(_, v)| PathBuf::from(v))
    };

    let sdk_root = get_env("ANDROID_HOME")
        .or_else(|| get_env("ANDROID_SDK_ROOT"))
        .ok_or_else(|| {
            "toolchain Android ausente: defina `ANDROID_HOME` (ou `ANDROID_SDK_ROOT`) apontando para um Android SDK válido."
                .to_owned()
        })?;

    if !sdk_root.is_dir() {
        return Err(format!(
            "toolchain Android ausente: diretório do Android SDK não existe em `{}`.",
            sdk_root.display()
        ));
    }

    let ndk_root = resolve_ndk_root(&sdk_root, get_env("ANDROID_NDK_HOME"))?;
    let toolchain_bin = resolve_ndk_toolchain_bin(&ndk_root)?;
    let java_home = get_env("JAVA_HOME");

    check_gradle_available()?;
    check_java_compatibility(java_home.as_deref())?;

    Ok(AndroidEnv {
        sdk_root,
        ndk_root,
        toolchain_bin,
        java_home,
    })
}

fn resolve_ndk_root(sdk_root: &Path, explicit_ndk: Option<PathBuf>) -> Result<PathBuf, String> {
    if let Some(ndk) = explicit_ndk {
        if ndk.is_dir() {
            return Ok(ndk);
        }
        return Err(format!(
            "toolchain Android ausente: `ANDROID_NDK_HOME` aponta para diretório inexistente `{}`.",
            ndk.display()
        ));
    }

    let preferred = sdk_root.join("ndk").join("27.2.12479018");
    if preferred.is_dir() {
        return Ok(preferred);
    }

    let ndk_parent = sdk_root.join("ndk");
    if let Ok(entries) = fs::read_dir(&ndk_parent) {
        let mut versions: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        versions.sort();
        if let Some(last) = versions.pop() {
            return Ok(last);
        }
    }

    Err(format!(
        "toolchain Android ausente: nenhum NDK encontrado em `{}` (ou `ANDROID_NDK_HOME`).",
        ndk_parent.display()
    ))
}

fn resolve_ndk_toolchain_bin(ndk_root: &Path) -> Result<PathBuf, String> {
    let prebuilt_dir = ndk_root.join("toolchains").join("llvm").join("prebuilt");
    for tag in ["darwin-arm64", "darwin-x86_64", "linux-x86_64"] {
        let candidate = prebuilt_dir.join(tag).join("bin");
        if candidate.is_dir() {
            return Ok(candidate);
        }
    }
    Err(format!(
        "toolchain LLVM do NDK não encontrada em `{}`",
        prebuilt_dir.display()
    ))
}

fn find_llvm_readelf(env: &AndroidEnv) -> Option<PathBuf> {
    let in_ndk = env.toolchain_bin.join("llvm-readelf");
    if in_ndk.is_file() {
        return Some(in_ndk);
    }
    None
}

fn list_rustup_targets() -> Result<Vec<String>, String> {
    let out = Command::new("rustup")
        .args(["target", "list", "--installed"])
        .output()
        .map_err(|e| format!("falha ao executar `rustup target list --installed`: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "`rustup target list --installed` falhou ({})",
            out.status
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_owned)
        .collect())
}

fn check_gradle_available() -> Result<(), String> {
    let out = Command::new("gradle")
        .arg("--version")
        .output()
        .map_err(|e| format!("`gradle` não encontrado no PATH: {e}"))?;
    if !out.status.success() {
        return Err(format!("`gradle --version` falhou ({})", out.status));
    }
    Ok(())
}

fn check_java_compatibility(java_home: Option<&Path>) -> Result<(), String> {
    let java_bin = java_home.map_or_else(|| PathBuf::from("java"), |h| h.join("bin").join("java"));
    let out = Command::new(&java_bin)
        .arg("-version")
        .output()
        .map_err(|e| format!("falha ao executar `{}`: {e}", java_bin.display()))?;
    if !out.status.success() {
        return Err(format!(
            "`{} -version` falhou ({})",
            java_bin.display(),
            out.status
        ));
    }
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    if text.contains("version \"25.") && java_home.is_none() {
        return Err(
            "JDK 25 ativo sem `JAVA_HOME`: AGP 8.x/Gradle 8.13 requer `JAVA_HOME` apontando para JDK 17 ou 21."
                .to_owned(),
        );
    }
    Ok(())
}

fn build_ffi_for_target(repo_root: &Path, env: &AndroidEnv, triple: &str) -> Result<(), String> {
    let (clang_name, cc_key, ar_key, linker_key, extra_rustflags) = match triple {
        "aarch64-linux-android" => (
            "aarch64-linux-android24-clang",
            "CC_aarch64_linux_android",
            "AR_aarch64_linux_android",
            "CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER",
            Some((
                "CARGO_TARGET_AARCH64_LINUX_ANDROID_RUSTFLAGS",
                "-C link-arg=-Wl,-z,max-page-size=16384",
            )),
        ),
        "armv7-linux-androideabi" => (
            "armv7a-linux-androideabi24-clang",
            "CC_armv7_linux_androideabi",
            "AR_armv7_linux_androideabi",
            "CARGO_TARGET_ARMV7_LINUX_ANDROIDEABI_LINKER",
            None,
        ),
        _ => return Err(format!("target Android não suportado: {triple}")),
    };

    let clang = env.toolchain_bin.join(clang_name);
    let ar = env.toolchain_bin.join("llvm-ar");
    if !clang.is_file() {
        return Err(format!("compilador NDK ausente: {}", clang.display()));
    }
    if !ar.is_file() {
        return Err(format!("llvm-ar NDK ausente: {}", ar.display()));
    }

    println!("$ cargo build -p vultus-ffi --release --target {triple}");
    let mut cmd = Command::new("cargo");
    cmd.args(["build", "-p", "vultus-ffi", "--release", "--target", triple])
        .current_dir(repo_root)
        .env(cc_key, &clang)
        .env(ar_key, &ar)
        .env(linker_key, &clang);
    if triple == "armv7-linux-androideabi" {
        cmd.env("CARGO_TARGET_ARMV7_LINUX_ANDROID_LINKER", &clang);
    }
    if let Some((k, v)) = extra_rustflags {
        cmd.env(k, v);
    }

    let status = cmd
        .status()
        .map_err(|e| format!("falha ao compilar `vultus-ffi` para {triple}: {e}"))?;
    if !status.success() {
        return Err(format!(
            "`cargo build -p vultus-ffi --release --target {triple}` falhou ({status})"
        ));
    }
    Ok(())
}

fn stage_so_into_jnilibs(repo_root: &Path, triple: &str, abi: &str) -> Result<(), String> {
    let target_root = std::env::var_os("CARGO_TARGET_DIR")
        .filter(|v| !v.is_empty())
        .map_or_else(|| repo_root.join("target"), PathBuf::from);
    let src = target_root
        .join(triple)
        .join("release")
        .join("libvultus_ffi.so");
    if !src.is_file() {
        return Err(format!("biblioteca nativa não gerada: {}", src.display()));
    }
    let dst_dir = repo_root
        .join("android/vultus-sdk/src/main/jniLibs")
        .join(abi);
    fs::create_dir_all(&dst_dir)
        .map_err(|e| format!("falha ao criar {}: {e}", dst_dir.display()))?;
    let dst = dst_dir.join("libvultus_ffi.so");
    fs::copy(&src, &dst).map_err(|e| {
        format!(
            "falha ao copiar {} -> {}: {e}",
            src.display(),
            dst.display()
        )
    })?;
    Ok(())
}

fn run_gradle_task(repo_root: &Path, env: &AndroidEnv, task: &str) -> Result<(), String> {
    let android_dir = repo_root.join("android");
    println!("$ gradle -p android {task} --no-daemon");
    let mut cmd = Command::new("gradle");
    cmd.args([task, "--no-daemon"])
        .current_dir(&android_dir)
        .env("ANDROID_HOME", &env.sdk_root)
        .env("ANDROID_SDK_ROOT", &env.sdk_root);
    if let Some(jh) = &env.java_home {
        cmd.env("JAVA_HOME", jh);
    }
    let status = cmd
        .status()
        .map_err(|e| format!("falha ao executar `gradle {task}`: {e}"))?;
    if !status.success() {
        return Err(format!("`gradle {task}` falhou ({status})"));
    }
    Ok(())
}

/// Inspects a release AAR ZIP, validates layout/forbidden entries/ELF headers/symbols/`tract` reachability.
pub fn inspect_aar_file(
    aar_path: &Path,
    llvm_readelf: Option<&Path>,
) -> Result<AarInspectionReport, String> {
    let raw = fs::read(aar_path)
        .map_err(|e| format!("falha ao ler AAR `{}`: {e}", aar_path.display()))?;
    let aar_bytes = u64::try_from(raw.len()).unwrap_or(u64::MAX);
    let entries = parse_zip_entries(&raw)?;

    let mut map: BTreeMap<String, &ZipEntryMeta> = BTreeMap::new();
    for entry in &entries {
        if let Some(forbidden) = check_forbidden_aar_entry(&entry.name) {
            return Err(format!(
                "entrada proibida no AAR `{}`: `{}` ({forbidden})",
                aar_path.display(),
                entry.name
            ));
        }
        map.insert(entry.name.clone(), entry);
    }

    for required in [
        "AndroidManifest.xml",
        "classes.jar",
        "jni/arm64-v8a/libvultus_ffi.so",
        "jni/armeabi-v7a/libvultus_ffi.so",
    ] {
        if !map.contains_key(required) {
            return Err(format!(
                "AAR inválido `{}`: entrada obrigatória ausente `{required}`",
                aar_path.display()
            ));
        }
    }

    let temp = TempDirGuard::create("vultus-aar-inspect")?;
    let so_aarch64 = extract_aar_entry(aar_path, "jni/arm64-v8a/libvultus_ffi.so", &temp.path)?;
    let so_armeabi = extract_aar_entry(aar_path, "jni/armeabi-v7a/libvultus_ffi.so", &temp.path)?;

    let elf_aarch64 = verify_so_elf(&so_aarch64, "jni/arm64-v8a/libvultus_ffi.so", 2, 183)?;
    let elf_armeabi = verify_so_elf(&so_armeabi, "jni/armeabi-v7a/libvultus_ffi.so", 1, 40)?;

    verify_no_harness(&so_aarch64, "arm64-v8a")?;
    verify_no_harness(&so_armeabi, "armeabi-v7a")?;
    let classes_path = extract_aar_entry(aar_path, "classes.jar", &temp.path)?;
    verify_classes_jar(&classes_path)?;

    if let Some(readelf) = llvm_readelf {
        verify_so_with_readelf(readelf, &so_aarch64, "arm64-v8a")?;
        verify_so_with_readelf(readelf, &so_armeabi, "armeabi-v7a")?;
    }

    verify_tract_reachability(&so_aarch64, "arm64-v8a")?;
    verify_tract_reachability(&so_armeabi, "armeabi-v7a")?;

    let entry_aarch64 = map
        .get("jni/arm64-v8a/libvultus_ffi.so")
        .ok_or_else(|| "entrada arm64 ausente".to_owned())?;
    let entry_armeabi = map
        .get("jni/armeabi-v7a/libvultus_ffi.so")
        .ok_or_else(|| "entrada armv7 ausente".to_owned())?;
    let classes_entry = map
        .get("classes.jar")
        .ok_or_else(|| "entrada classes.jar ausente".to_owned())?;

    let mut bindings_comp: u64 = 0;
    let mut bindings_uncomp: u64 = 0;
    for entry in &entries {
        if entry.name.ends_with('/') || entry.name.starts_with("jni/") {
            continue;
        }
        bindings_comp = bindings_comp.saturating_add(entry.compressed_size);
        bindings_uncomp = bindings_uncomp.saturating_add(entry.uncompressed_size);
    }

    Ok(AarInspectionReport {
        aar_bytes,
        arm64: AbiSizeMetrics {
            abi: "arm64-v8a".to_owned(),
            compressed_bytes: entry_aarch64.compressed_size,
            uncompressed_bytes: entry_aarch64.uncompressed_size,
            elf: elf_aarch64,
        },
        armv7: AbiSizeMetrics {
            abi: "armeabi-v7a".to_owned(),
            compressed_bytes: entry_armeabi.compressed_size,
            uncompressed_bytes: entry_armeabi.uncompressed_size,
            elf: elf_armeabi,
        },
        bindings_compressed_bytes: bindings_comp,
        bindings_uncompressed_bytes: bindings_uncomp,
        classes_jar_compressed_bytes: classes_entry.compressed_size,
        classes_jar_uncompressed_bytes: classes_entry.uncompressed_size,
    })
}

fn check_forbidden_aar_entry(name: &str) -> Option<&'static str> {
    let lower = name.to_ascii_lowercase();
    let ext = Path::new(&lower).extension().and_then(|e| e.to_str());
    if matches!(ext, Some("onnx" | "tflite" | "ort" | "param")) {
        return Some("pesos de modelo não permitidos no AAR");
    }
    if lower.contains("onnxruntime") {
        return Some("runtime ORT de host não permitido no AAR");
    }
    if lower.contains("fixtures/")
        || matches!(ext, Some("jpg" | "jpeg"))
        || (ext == Some("png") && !lower.contains("/res/"))
    {
        return Some("fixtures ou imagens de teste não permitidas no AAR");
    }
    None
}

fn extract_aar_entry(aar_path: &Path, entry: &str, temp_dir: &Path) -> Result<PathBuf, String> {
    let out = Command::new("unzip")
        .args(["-p"])
        .arg(aar_path)
        .arg(entry)
        .output()
        .map_err(|e| format!("falha ao extrair `{entry}` via `unzip`: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "`unzip -p {} {entry}` falhou ({})",
            aar_path.display(),
            out.status
        ));
    }
    let safe_name = entry.replace('/', "_");
    let dst = temp_dir.join(safe_name);
    fs::write(&dst, &out.stdout)
        .map_err(|e| format!("falha ao gravar `{}` extraído: {e}", dst.display()))?;
    Ok(dst)
}

fn verify_so_elf(
    so_path: &Path,
    entry_label: &str,
    expected_class: u8,
    expected_machine: u16,
) -> Result<ElfHeaderInfo, String> {
    let bytes =
        fs::read(so_path).map_err(|e| format!("falha ao ler `{}`: {e}", so_path.display()))?;
    let info = parse_elf_header(&bytes)?;
    if info.ei_class != expected_class || info.e_machine != expected_machine {
        return Err(format!(
            "ELF de arquitetura errada em `{entry_label}`: esperado (EI_CLASS={expected_class}, e_machine={expected_machine}), \
             obtido (EI_CLASS={}, e_machine={})",
            info.ei_class, info.e_machine
        ));
    }
    Ok(info)
}

/// Parses the ELF identification class and machine field (`EI_CLASS`, `e_machine`) from raw bytes.
pub fn parse_elf_header(bytes: &[u8]) -> Result<ElfHeaderInfo, String> {
    if bytes.len() < 20 {
        return Err("arquivo ELF truncado (< 20 bytes)".to_owned());
    }
    if bytes.get(..4) != Some(&[0x7f, b'E', b'L', b'F']) {
        return Err("assinatura mágica ELF (\\x7fELF) ausente".to_owned());
    }
    let ei_class = *bytes
        .get(4)
        .ok_or_else(|| "byte EI_CLASS ausente".to_owned())?;
    let ei_data = *bytes
        .get(5)
        .ok_or_else(|| "byte EI_DATA ausente".to_owned())?;
    if ei_data != 1 {
        return Err(format!(
            "endianness ELF inesperada (EI_DATA={ei_data}, esperado little-endian=1)"
        ));
    }
    let lo = *bytes
        .get(18)
        .ok_or_else(|| "e_machine[0] ausente".to_owned())?;
    let hi = *bytes
        .get(19)
        .ok_or_else(|| "e_machine[1] ausente".to_owned())?;
    let e_machine = u16::from_le_bytes([lo, hi]);
    Ok(ElfHeaderInfo {
        ei_class,
        e_machine,
    })
}

fn verify_so_with_readelf(readelf: &Path, so_path: &Path, abi: &str) -> Result<(), String> {
    let dyn_out = Command::new(readelf)
        .args(["-d"])
        .arg(so_path)
        .output()
        .map_err(|e| format!("falha ao executar `llvm-readelf -d`: {e}"))?;
    if !dyn_out.status.success() {
        return Err(format!(
            "`llvm-readelf -d` falhou para {abi} ({})",
            dyn_out.status
        ));
    }
    let dyn_text = String::from_utf8_lossy(&dyn_out.stdout);
    for forbidden in FORBIDDEN_NEEDED_LIBS {
        if dyn_text.contains(forbidden) {
            return Err(format!(
                "dependência dinâmica proibida `{forbidden}` encontrada em {abi}"
            ));
        }
    }

    let sym_out = Command::new(readelf)
        .args(["--dyn-syms"])
        .arg(so_path)
        .output()
        .map_err(|e| format!("falha ao executar `llvm-readelf --dyn-syms`: {e}"))?;
    if !sym_out.status.success() {
        return Err(format!(
            "`llvm-readelf --dyn-syms` falhou para {abi} ({})",
            sym_out.status
        ));
    }
    let sym_text = String::from_utf8_lossy(&sym_out.stdout);
    for sym in REQUIRED_EXPORTED_SYMBOLS {
        if !sym_text.contains(sym) {
            return Err(format!(
                "símbolo exportado obrigatório `{sym}` ausente em {abi} (.dynsym)"
            ));
        }
    }
    Ok(())
}

/// Fails if any T18 test-harness marker (symbol, module, fixture id) is present in a shipped `.so`.
fn verify_no_harness(so_path: &Path, abi: &str) -> Result<(), String> {
    let bytes = fs::read(so_path).map_err(|e| {
        format!(
            "falha ao ler `{}` para checagem de harness: {e}",
            so_path.display()
        )
    })?;
    for marker in HARNESS_MARKERS {
        let needle = marker.as_bytes();
        if bytes.windows(needle.len()).any(|w| w == needle) {
            return Err(format!(
                "marcador do harness de teste `{marker}` presente na biblioteca nativa do AAR ({abi})"
            ));
        }
    }
    Ok(())
}

/// Checks that the shipped `classes.jar` has the vault classes and no test-only class.
fn verify_classes_jar(classes_path: &Path) -> Result<(), String> {
    let bytes = fs::read(classes_path)
        .map_err(|e| format!("falha ao ler `{}`: {e}", classes_path.display()))?;
    let entries = parse_zip_entries(&bytes)?;
    for required in REQUIRED_VAULT_CLASSES {
        if !entries.iter().any(|e| e.name == *required) {
            return Err(format!(
                "classe obrigatória do cofre ausente em classes.jar: `{required}`"
            ));
        }
    }
    for entry in &entries {
        for marker in FORBIDDEN_CLASS_MARKERS {
            if entry.name.contains(marker) {
                return Err(format!(
                    "classe de teste `{}` presente em classes.jar (marcador `{marker}`)",
                    entry.name
                ));
            }
        }
    }
    Ok(())
}

fn verify_tract_reachability(so_path: &Path, abi: &str) -> Result<(), String> {
    let bytes = fs::read(so_path).map_err(|e| {
        format!(
            "falha ao ler `{}` para checagem de LTO: {e}",
            so_path.display()
        )
    })?;
    for needle in [b"tract BlazeFace".as_slice(), b"tract SFace".as_slice()] {
        if !bytes.windows(needle.len()).any(|w| w == needle) {
            return Err(format!(
                "runtime `tract` não alcançável após LTO em {abi}: marcador `{}` ausente",
                String::from_utf8_lossy(needle)
            ));
        }
    }
    Ok(())
}

/// Validates measured AAR sizes against `bench/budgets.toml` (`REQ-PRF-005`).
pub fn verify_android_budgets(
    budgets: &BudgetsFile,
    report: &AarInspectionReport,
) -> Result<(), String> {
    let mut checks: BTreeMap<&str, u64> = BTreeMap::new();
    checks.insert(
        "low.android-arm64-v8a.tract.core_android_arm64_v8a.stripped_bytes",
        report.arm64.uncompressed_bytes,
    );
    checks.insert(
        "low.android-armeabi-v7a.tract.core_android_armeabi_v7a.stripped_bytes",
        report.armv7.uncompressed_bytes,
    );

    for (budget_id, measured) in checks {
        let entry = budgets
            .budget
            .iter()
            .find(|b| b.id == budget_id)
            .ok_or_else(|| format!("orçamento `{budget_id}` ausente em bench/budgets.toml"))?;
        if entry.status == "active"
            && let Some(limit) = entry.limit
        {
            #[allow(clippy::cast_precision_loss)]
            let measured_f = measured as f64;
            if measured_f > limit {
                return Err(format!(
                    "orçamento Android excedido em `{budget_id}`: medido={measured} B > limite={limit:.0} B"
                ));
            }
        }
    }

    let max_abi_compressed = report
        .arm64
        .compressed_bytes
        .max(report.armv7.compressed_bytes);
    let single_abi_download = max_abi_compressed.saturating_add(report.bindings_compressed_bytes);
    if single_abi_download > SINGLE_ABI_ENVELOPE_BYTES {
        return Err(format!(
            "envelope single-ABI (core+bindings) excede 30 MB: medido={single_abi_download} B > {SINGLE_ABI_ENVELOPE_BYTES} B"
        ));
    }

    Ok(())
}

fn print_aar_report(report: &AarInspectionReport) {
    println!("\n=== Vultus Android AAR Inspection ===");
    println!("AAR total (ZIP): {} B", report.aar_bytes);
    println!(
        "  {:<12}: compressed={} B, uncompressed={} B (EI_CLASS={}, e_machine={})",
        report.arm64.abi,
        report.arm64.compressed_bytes,
        report.arm64.uncompressed_bytes,
        report.arm64.elf.ei_class,
        report.arm64.elf.e_machine
    );
    println!(
        "  {:<12}: compressed={} B, uncompressed={} B (EI_CLASS={}, e_machine={})",
        report.armv7.abi,
        report.armv7.compressed_bytes,
        report.armv7.uncompressed_bytes,
        report.armv7.elf.ei_class,
        report.armv7.elf.e_machine
    );
    println!(
        "  bindings+res: compressed={} B, uncompressed={} B (classes.jar={}/{} B)",
        report.bindings_compressed_bytes,
        report.bindings_uncompressed_bytes,
        report.classes_jar_compressed_bytes,
        report.classes_jar_uncompressed_bytes
    );
}

/// Parses ZIP central directory records from a complete `.aar`/`.zip` byte buffer.
pub fn parse_zip_entries(zip_bytes: &[u8]) -> Result<Vec<ZipEntryMeta>, String> {
    let eocd_offset = find_eocd(zip_bytes)?;
    let total_entries = read_u16_le(zip_bytes, eocd_offset + 10)?;
    let cd_offset = usize::try_from(read_u32_le(zip_bytes, eocd_offset + 16)?)
        .map_err(|_| "offset do diretório central excede usize".to_owned())?;

    let mut cursor = cd_offset;
    let mut out = Vec::with_capacity(usize::from(total_entries));
    for _ in 0..total_entries {
        if zip_bytes.get(cursor..cursor + 4) != Some(&[0x50, 0x4b, 0x01, 0x02]) {
            return Err("assinatura do Central Directory ZIP inválida".to_owned());
        }
        let compressed_size = u64::from(read_u32_le(zip_bytes, cursor + 20)?);
        let uncompressed_size = u64::from(read_u32_le(zip_bytes, cursor + 24)?);
        let name_len = usize::from(read_u16_le(zip_bytes, cursor + 28)?);
        let extra_len = usize::from(read_u16_le(zip_bytes, cursor + 30)?);
        let comment_len = usize::from(read_u16_le(zip_bytes, cursor + 32)?);

        let name_start = cursor + 46;
        let name_end = name_start + name_len;
        let name_slice = zip_bytes
            .get(name_start..name_end)
            .ok_or_else(|| "nome de entrada ZIP truncado".to_owned())?;
        let name = String::from_utf8_lossy(name_slice).into_owned();

        out.push(ZipEntryMeta {
            name,
            compressed_size,
            uncompressed_size,
        });
        cursor = name_end + extra_len + comment_len;
    }
    Ok(out)
}

fn find_eocd(zip_bytes: &[u8]) -> Result<usize, String> {
    if zip_bytes.len() < 22 {
        return Err("arquivo ZIP/AAR truncado (< 22 bytes)".to_owned());
    }
    let min_pos = zip_bytes.len().saturating_sub(22 + 65_535);
    let mut pos = zip_bytes.len() - 22;
    loop {
        if zip_bytes.get(pos..pos + 4) == Some(&[0x50, 0x4b, 0x05, 0x06]) {
            return Ok(pos);
        }
        if pos == min_pos {
            break;
        }
        pos -= 1;
    }
    Err("marcador EOCD do ZIP/AAR não encontrado".to_owned())
}

fn read_u16_le(bytes: &[u8], offset: usize) -> Result<u16, String> {
    let b0 = *bytes
        .get(offset)
        .ok_or_else(|| "leitura u16 fora dos limites ZIP".to_owned())?;
    let b1 = *bytes
        .get(offset + 1)
        .ok_or_else(|| "leitura u16 fora dos limites ZIP".to_owned())?;
    Ok(u16::from_le_bytes([b0, b1]))
}

fn read_u32_le(bytes: &[u8], offset: usize) -> Result<u32, String> {
    let slice = bytes
        .get(offset..offset + 4)
        .ok_or_else(|| "leitura u32 fora dos limites ZIP".to_owned())?;
    let arr: [u8; 4] = slice
        .try_into()
        .map_err(|_| "slice inválido para u32".to_owned())?;
    Ok(u32::from_le_bytes(arr))
}

/// Builds an uncompressed (STORE) ZIP archive in pure Rust for isolated negative AAR tests.
pub fn build_stored_zip(entries: &[(&str, &[u8])]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut cd = Vec::new();

    for &(name, data) in entries {
        let local_offset = u32::try_from(out.len()).map_err(|_| "ZIP excede 4 GiB".to_owned())?;
        let name_bytes = name.as_bytes();
        let name_len =
            u16::try_from(name_bytes.len()).map_err(|_| "nome de entrada longo".to_owned())?;
        let data_len = u32::try_from(data.len()).map_err(|_| "entrada excede 4 GiB".to_owned())?;
        let crc = crc32_ieee(data);

        out.extend_from_slice(&[0x50, 0x4b, 0x03, 0x04]);
        out.extend_from_slice(&20_u16.to_le_bytes());
        out.extend_from_slice(&0_u16.to_le_bytes());
        out.extend_from_slice(&0_u16.to_le_bytes());
        out.extend_from_slice(&0_u16.to_le_bytes());
        out.extend_from_slice(&0_u16.to_le_bytes());
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&data_len.to_le_bytes());
        out.extend_from_slice(&data_len.to_le_bytes());
        out.extend_from_slice(&name_len.to_le_bytes());
        out.extend_from_slice(&0_u16.to_le_bytes());
        out.extend_from_slice(name_bytes);
        out.extend_from_slice(data);

        cd.extend_from_slice(&[0x50, 0x4b, 0x01, 0x02]);
        cd.extend_from_slice(&20_u16.to_le_bytes());
        cd.extend_from_slice(&20_u16.to_le_bytes());
        cd.extend_from_slice(&0_u16.to_le_bytes());
        cd.extend_from_slice(&0_u16.to_le_bytes());
        out_zero_time(&mut cd);
        cd.extend_from_slice(&crc.to_le_bytes());
        cd.extend_from_slice(&data_len.to_le_bytes());
        cd.extend_from_slice(&data_len.to_le_bytes());
        cd.extend_from_slice(&name_len.to_le_bytes());
        cd.extend_from_slice(&0_u16.to_le_bytes());
        cd.extend_from_slice(&0_u16.to_le_bytes());
        cd.extend_from_slice(&0_u16.to_le_bytes());
        cd.extend_from_slice(&0_u16.to_le_bytes());
        cd.extend_from_slice(&0_u32.to_le_bytes());
        cd.extend_from_slice(&local_offset.to_le_bytes());
        cd.extend_from_slice(name_bytes);
    }

    let cd_offset = u32::try_from(out.len()).map_err(|_| "ZIP excede 4 GiB".to_owned())?;
    let cd_size = u32::try_from(cd.len()).map_err(|_| "CD excede 4 GiB".to_owned())?;
    let count = u16::try_from(entries.len()).map_err(|_| "muitas entradas".to_owned())?;

    out.extend_from_slice(&cd);
    out.extend_from_slice(&[0x50, 0x4b, 0x05, 0x06]);
    out.extend_from_slice(&0_u16.to_le_bytes());
    out.extend_from_slice(&0_u16.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0_u16.to_le_bytes());
    Ok(out)
}

fn out_zero_time(buf: &mut Vec<u8>) {
    buf.extend_from_slice(&0_u16.to_le_bytes());
    buf.extend_from_slice(&0_u16.to_le_bytes());
}

fn crc32_ieee(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFF_u32;
    for &b in data {
        crc ^= u32::from(b);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

/// Negative cases N5–N7 of the Android gate: T18 test-harness leakage and missing vault classes.
fn selftest_harness_cases(
    aar_path: &Path,
    temp: &Path,
    manifest: &[u8],
    classes: &[u8],
    arm64_so: &[u8],
    readelf: Option<&Path>,
) -> Result<(), String> {
    // N5: marcador do harness de teste dentro da biblioteca nativa do AAR
    let v7_so_bytes = fs::read(extract_aar_entry(
        aar_path,
        "jni/armeabi-v7a/libvultus_ffi.so",
        temp,
    )?)
    .map_err(|e| format!("falha ao ler armv7 .so: {e}"))?;
    let mut tainted_so = arm64_so.to_vec();
    tainted_so.extend_from_slice(b"Java_com_vultus_storagetest_Harness_nativeCreate");
    let tainted_zip = build_stored_zip(&[
        ("AndroidManifest.xml", manifest),
        ("classes.jar", classes),
        ("jni/arm64-v8a/libvultus_ffi.so", &tainted_so),
        ("jni/armeabi-v7a/libvultus_ffi.so", &v7_so_bytes),
    ])?;
    let tainted_aar = temp.join("tainted_so.aar");
    fs::write(&tainted_aar, tainted_zip)
        .map_err(|e| format!("falha ao gravar tainted_so.aar: {e}"))?;
    let err_n5 = inspect_aar_file(&tainted_aar, readelf)
        .err()
        .ok_or_else(|| "N5: esperado erro para harness na biblioteca nativa".to_owned())?;
    if !err_n5.contains("harness de teste") {
        return Err(format!("N5: diagnóstico inesperado: {err_n5}"));
    }
    println!("[N5 harness no .so] PASS -> {err_n5}");

    // N6: classe de teste dentro de classes.jar
    let tainted_classes = build_stored_zip(&[
        ("com/vultus/sdk/storage/AndroidTemplateVault.class", b"x"),
        ("com/vultus/sdk/storage/AndroidKeyStoreProvider.class", b"x"),
        ("com/vultus/sdk/storage/VaultFacade.class", b"x"),
        ("com/vultus/storagetest/Harness.class", b"x"),
    ])?;
    let tainted_classes_path = temp.join("tainted_classes.jar");
    fs::write(&tainted_classes_path, tainted_classes)
        .map_err(|e| format!("falha ao gravar tainted_classes.jar: {e}"))?;
    let err_n6 = verify_classes_jar(&tainted_classes_path)
        .err()
        .ok_or_else(|| "N6: esperado erro para classe de teste no classes.jar".to_owned())?;
    if !err_n6.contains("classe de teste") {
        return Err(format!("N6: diagnóstico inesperado: {err_n6}"));
    }
    println!("[N6 classe de teste no classes.jar] PASS -> {err_n6}");

    // N7: classe obrigatória do cofre ausente
    let missing_vault = build_stored_zip(&[("com/vultus/sdk/VultusSdk.class", b"x")])?;
    let missing_vault_path = temp.join("missing_vault.jar");
    fs::write(&missing_vault_path, missing_vault)
        .map_err(|e| format!("falha ao gravar missing_vault.jar: {e}"))?;
    let err_n7 = verify_classes_jar(&missing_vault_path)
        .err()
        .ok_or_else(|| "N7: esperado erro para classe do cofre ausente".to_owned())?;
    if !err_n7.contains("classe obrigatória do cofre") {
        return Err(format!("N7: diagnóstico inesperado: {err_n7}"));
    }
    println!("[N7 cofre ausente no classes.jar] PASS -> {err_n7}");

    Ok(())
}

/// Runs the 4 negative Android gate proofs on temporary copies (`AC5`).
/// N8: kotlinc ausente / versão errada / versão certa (entradas sintéticas, ambiente intocado).
fn selftest_kotlinc_cases() -> Result<(), String> {
    let missing = check_kotlinc_output(None)
        .err()
        .ok_or_else(|| "N8a: esperado erro para kotlinc ausente".to_owned())?;
    if !missing.contains("kotlinc")
        || !missing.contains(KOTLINC_PINNED)
        || !missing.contains(KOTLINC_URL)
    {
        return Err(format!("N8a: diagnóstico inesperado: {missing}"));
    }
    let fake = Path::new("/fake/kotlinc");
    let wrong = check_kotlinc_output(Some((fake, "info: kotlinc-jvm 2.0.21 (JRE 21)")))
        .err()
        .ok_or_else(|| "N8b: esperado erro para versão errada".to_owned())?;
    if !wrong.contains("2.0.21") || !wrong.contains(KOTLINC_PINNED) {
        return Err(format!("N8b: diagnóstico inesperado: {wrong}"));
    }
    let pinned = format!("info: kotlinc-jvm {KOTLINC_PINNED} (JRE 21)");
    check_kotlinc_output(Some((fake, &pinned)))
        .map_err(|e| format!("N8c: versão fixada deveria passar: {e}"))?;
    println!("[N8 kotlinc ausente/errado] PASS -> {missing}");
    Ok(())
}

pub fn run_android_selftest(ctx: &GateCtx) -> Result<(), String> {
    let aar_path = ctx.repo_root.join(AAR_REL_PATH);
    if !aar_path.is_file() {
        return Err(format!(
            "AAR release não encontrado em `{}`; rode `cargo xtask android` antes de `--selftest`.",
            aar_path.display()
        ));
    }

    let temp = TempDirGuard::create("vultus-android-selftest")?;
    let env_vars: Vec<(String, String)> = std::env::vars().collect();
    let installed_targets = list_rustup_targets()?;
    let android_env = discover_android_env(&env_vars, &installed_targets)?;
    let readelf = find_llvm_readelf(&android_env);

    // N1: Toolchain ausente (SDK ausente e target Rust ausente)
    let empty_env: Vec<(String, String)> = Vec::new();
    let err_missing_sdk = discover_android_env(&empty_env, &installed_targets)
        .err()
        .ok_or_else(|| "N1a: esperado erro para ANDROID_HOME ausente".to_owned())?;
    if !err_missing_sdk.contains("ANDROID_HOME") {
        return Err(format!("N1a: diagnóstico inesperado: {err_missing_sdk}"));
    }
    let only_host = vec!["aarch64-apple-darwin".to_owned()];
    let err_missing_target = discover_android_env(&env_vars, &only_host)
        .err()
        .ok_or_else(|| "N1b: esperado erro para target Rust ausente".to_owned())?;
    if !err_missing_target.contains("aarch64-linux-android") {
        return Err(format!("N1b: diagnóstico inesperado: {err_missing_target}"));
    }
    println!("[N1 toolchain ausente] PASS -> {err_missing_target}");

    selftest_kotlinc_cases()?;

    // Extract real entries from the built AAR for N2 and N3
    let manifest = fs::read(extract_aar_entry(
        &aar_path,
        "AndroidManifest.xml",
        &temp.path,
    )?)
    .map_err(|e| format!("falha ao ler manifest: {e}"))?;
    let classes = fs::read(extract_aar_entry(&aar_path, "classes.jar", &temp.path)?)
        .map_err(|e| format!("falha ao ler classes.jar: {e}"))?;
    let arm64_so = fs::read(extract_aar_entry(
        &aar_path,
        "jni/arm64-v8a/libvultus_ffi.so",
        &temp.path,
    )?)
    .map_err(|e| format!("falha ao ler arm64 .so: {e}"))?;

    // N2: ABI faltante (omitindo armeabi-v7a)
    let missing_abi_zip = build_stored_zip(&[
        ("AndroidManifest.xml", &manifest),
        ("classes.jar", &classes),
        ("jni/arm64-v8a/libvultus_ffi.so", &arm64_so),
    ])?;
    let missing_abi_aar = temp.path.join("missing_abi.aar");
    fs::write(&missing_abi_aar, missing_abi_zip)
        .map_err(|e| format!("falha ao gravar missing_abi.aar: {e}"))?;
    let err_n2 = inspect_aar_file(&missing_abi_aar, readelf.as_deref())
        .err()
        .ok_or_else(|| "N2: esperado erro para ABI faltante".to_owned())?;
    if !err_n2.contains("armeabi-v7a") {
        return Err(format!("N2: diagnóstico inesperado: {err_n2}"));
    }
    println!("[N2 ABI faltante] PASS -> {err_n2}");

    // N3: ELF de arquitetura errada (colocando arm64 ELF dentro de armeabi-v7a)
    let wrong_arch_zip = build_stored_zip(&[
        ("AndroidManifest.xml", &manifest),
        ("classes.jar", &classes),
        ("jni/arm64-v8a/libvultus_ffi.so", &arm64_so),
        ("jni/armeabi-v7a/libvultus_ffi.so", &arm64_so),
    ])?;
    let wrong_arch_aar = temp.path.join("wrong_arch.aar");
    fs::write(&wrong_arch_aar, wrong_arch_zip)
        .map_err(|e| format!("falha ao gravar wrong_arch.aar: {e}"))?;
    let err_n3 = inspect_aar_file(&wrong_arch_aar, readelf.as_deref())
        .err()
        .ok_or_else(|| "N3: esperado erro para ELF de arquitetura errada".to_owned())?;
    if !err_n3.contains("ELF de arquitetura errada") {
        return Err(format!("N3: diagnóstico inesperado: {err_n3}"));
    }
    println!("[N3 ELF arq errada] PASS -> {err_n3}");

    selftest_harness_cases(
        &aar_path,
        &temp.path,
        &manifest,
        &classes,
        &arm64_so,
        readelf.as_deref(),
    )?;

    // N4: Orçamento excedido em cópia temporária
    let report = inspect_aar_file(&aar_path, readelf.as_deref())?;
    let mut budgets = load_and_validate_budgets(&ctx.repo_root)?;
    for entry in &mut budgets.budget {
        if entry.id == "low.android-arm64-v8a.tract.core_android_arm64_v8a.stripped_bytes" {
            "active".clone_into(&mut entry.status);
            entry.limit = Some(1000.0);
        }
    }
    let err_n4 = verify_android_budgets(&budgets, &report)
        .err()
        .ok_or_else(|| "N4: esperado erro para orçamento excedido".to_owned())?;
    if !err_n4.contains("orçamento Android excedido") {
        return Err(format!("N4: diagnóstico inesperado: {err_n4}"));
    }
    println!("[N4 orçamento excedido] PASS -> {err_n4}");

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn synthetic_elf(ei_class: u8, e_machine: u16) -> Vec<u8> {
        let mut buf = vec![0_u8; 64];
        buf[0..4].copy_from_slice(&[0x7f, b'E', b'L', b'F']);
        buf[4] = ei_class;
        buf[5] = 1;
        buf[18..20].copy_from_slice(&e_machine.to_le_bytes());
        buf.extend_from_slice(b"tract BlazeFace tract SFace");
        buf
    }

    #[test]
    fn zip_and_elf_parsers_detect_missing_abi_and_wrong_arch() {
        let elf_aarch64 = synthetic_elf(2, 183);
        let elf_armeabi = synthetic_elf(1, 40);
        let ok_zip = build_stored_zip(&[
            ("AndroidManifest.xml", b"<manifest/>"),
            ("classes.jar", b"jar"),
            ("jni/arm64-v8a/libvultus_ffi.so", &elf_aarch64),
            ("jni/armeabi-v7a/libvultus_ffi.so", &elf_armeabi),
        ])
        .unwrap();
        let entries = parse_zip_entries(&ok_zip).unwrap();
        assert_eq!(entries.len(), 4);

        let parsed_aarch64 = parse_elf_header(&elf_aarch64).unwrap();
        assert_eq!(parsed_aarch64.ei_class, 2);
        assert_eq!(parsed_aarch64.e_machine, 183);

        let temp = TempDirGuard::create("vultus-xtask-android-unit").unwrap();
        let bad_aar = temp.path.join("bad_arch.aar");
        let bad_zip = build_stored_zip(&[
            ("AndroidManifest.xml", b"<manifest/>"),
            ("classes.jar", b"jar"),
            ("jni/arm64-v8a/libvultus_ffi.so", &elf_aarch64),
            ("jni/armeabi-v7a/libvultus_ffi.so", &elf_aarch64),
        ])
        .unwrap();
        fs::write(&bad_aar, bad_zip).unwrap();
        let err = inspect_aar_file(&bad_aar, None).unwrap_err();
        assert!(err.contains("ELF de arquitetura errada"));
    }

    #[test]
    fn kotlinc_version_is_parsed_and_pinned() {
        assert_eq!(
            parse_kotlinc_version("WARNING: x\ninfo: kotlinc-jvm 2.1.20 (JRE 25.0.2)\n").as_deref(),
            Some("2.1.20")
        );
        assert_eq!(parse_kotlinc_version("lixo"), None);
        let p = Path::new("/k/kotlinc");
        assert!(
            check_kotlinc_output(None)
                .unwrap_err()
                .contains(KOTLINC_URL)
        );
        assert!(check_kotlinc_output(Some((p, "kotlinc-jvm 2.0.21 (JRE 21)"))).is_err());
        assert!(check_kotlinc_output(Some((p, "kotlinc-jvm 2.1.20 (JRE 21)"))).is_ok());
        assert!(check_kotlinc_output(Some((p, "sem versão"))).is_err());
    }

    #[test]
    fn discover_android_env_reports_missing_toolchain_cleanly() {
        let targets = vec!["aarch64-apple-darwin".to_owned()];
        let err = discover_android_env(&[], &targets).unwrap_err();
        assert!(err.contains("aarch64-linux-android"));
    }
}
