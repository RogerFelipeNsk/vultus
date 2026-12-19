use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use vultus_core::frame::{
    FrameOrientation, FramePlanes, FrameRef, PixelFormat, Rotation, YuvRange,
};
use vultus_core::model::{FaceDetector, ModelDescriptor, ModelId, ModelTask};
use vultus_infer::ThreadConfig;
use vultus_infer::blazeface::BLAZEFACE_INPUT_SIZE;
use vultus_infer::preprocess::{ChannelOrder, Normalization, preprocess_letterbox_nchw_into};
use vultus_infer::tract_rt::TractBlazeFaceDetector;
use vultus_infer::yuv::FrameScratch;

use crate::bench_runtime::TempDirGuard;
use crate::gates::GateCtx;
use crate::models::resolve_model_artifact;

pub const IOS_DEPLOYMENT_TARGET: &str = "16.0";
const EXPECTED_MINOS_MAJOR: u32 = 16;
const TARGET_DEVICE: &str = "aarch64-apple-ios";
const TARGET_SIMULATOR: &str = "aarch64-apple-ios-sim";

const XCFRAMEWORK_REL_PATH: &str = "ios/build/VultusFFI.xcframework";
const FIXTURE_ID01_REL_PATH: &str = "bench/fixtures/faces/id01_a.jpg";
const FIXTURE_ID01_SHA256: &str =
    "06fa9a161953c0a53edb6efa568af36c3a5ef48d41f01ef0b9e8f68bec7127dc";

const REQUIRED_C_SYMBOLS: &[&str] = &[
    "_vultus_ffi_version",
    "_vultus_engine_create",
    "_vultus_engine_create_detector",
    "_vultus_engine_destroy",
    "_vultus_preprocess_frame",
    "_vultus_analyze_frame",
    "_vultus_error_free",
];

const FORBIDDEN_SYMBOLS_SUBSTRINGS: &[&str] = &[
    "Java_com_vultus_sdk",
    "TractSfaceEmbedder",
    "align_face_112x112",
];

const FORBIDDEN_MARKER_BYTES: &[&[u8]] = &[b"tract SFace", b"Java_com_vultus_sdk"];

const FORBIDDEN_LINKED_DYLIBS: &[&str] = &["libonnxruntime", "libc++_shared", "libjvm"];

const PLATFORM_IOS: u32 = 2;
const PLATFORM_IOSSIMULATOR: u32 = 7;

#[derive(Debug, Clone)]
pub struct IosEnv {
    pub xcode_version: String,
    pub iphoneos_sdk_path: PathBuf,
    pub iphonesimulator_sdk_path: PathBuf,
    pub iphoneos_sdk_version: String,
    pub iphonesimulator_sdk_version: String,
    pub simulator_udid: Option<String>,
    pub simulator_label: Option<String>,
}

#[derive(Debug, Clone)]
pub struct VariantMetrics {
    pub identifier: String,
    pub static_lib_bytes: u64,
    pub platform: u32,
    pub minos_major: u32,
    pub minos_minor: u32,
    pub object_count: usize,
}

#[derive(Debug, Clone)]
pub struct XcframeworkInspectionReport {
    pub total_bytes: u64,
    pub device: VariantMetrics,
    pub simulator: VariantMetrics,
}

#[derive(Deserialize)]
struct InfoPlistJson {
    #[serde(rename = "CFBundlePackageType")]
    package_type: String,
    #[serde(rename = "AvailableLibraries")]
    available_libraries: Vec<AvailableLibraryJson>,
}

#[derive(Deserialize)]
struct AvailableLibraryJson {
    #[serde(rename = "LibraryIdentifier")]
    library_identifier: String,
    #[serde(rename = "LibraryPath")]
    library_path: String,
    #[serde(rename = "HeadersPath")]
    headers_path: String,
    #[serde(rename = "SupportedArchitectures")]
    supported_architectures: Vec<String>,
    #[serde(rename = "SupportedPlatform")]
    supported_platform: String,
    #[serde(rename = "SupportedPlatformVariant")]
    supported_platform_variant: Option<String>,
}

#[derive(Serialize)]
struct RustReferenceReport {
    blazeface_sha256: String,
    fixture_sha256: String,
    id01_raw: ReferenceOutcome,
    synthetic_nv12: ReferenceOutcome,
    orientation_upright_digest: u64,
    orientation_upright_width: u32,
    orientation_upright_height: u32,
}

#[derive(Serialize)]
struct ReferenceOutcome {
    upright_width: u32,
    upright_height: u32,
    tensor_len: u32,
    tensor_digest_fnv1a: u64,
    faces_detected: u32,
    top_bbox_x: f32,
    top_bbox_y: f32,
    top_bbox_w: f32,
    top_bbox_h: f32,
    top_confidence: f32,
    embedding_len: u32,
    embedding_digest_fnv1a: u64,
}

/// Gate entrypoint registered in `GATES` (`in_ci: false`).
pub fn run_ios_gate(ctx: &GateCtx) -> Result<(), String> {
    run_ios_full(ctx)
}

/// Executes `cargo xtask ios` (`--inspect-xcframework`, `--selftest`, or full build + verify).
pub fn run_ios_cli(
    ctx: &GateCtx,
    inspect_xcframework_path: Option<&Path>,
    run_selftest: bool,
) -> Result<(), String> {
    if run_selftest {
        return run_ios_selftest(ctx);
    }
    if let Some(xcfw_path) = inspect_xcframework_path {
        let report = inspect_xcframework(xcfw_path)?;
        print_xcframework_report(&report);
        println!("\niOS XCFramework inspection: OK");
        return Ok(());
    }
    run_ios_full(ctx)
}

fn run_ios_full(ctx: &GateCtx) -> Result<(), String> {
    let installed_targets = list_rustup_targets()?;
    let env = discover_ios_env_host(&installed_targets)?;

    println!(
        "=== Vultus iOS Gate ({}, iphoneos={}, iphonesimulator={}, deployment_target={}) ===",
        env.xcode_version,
        env.iphoneos_sdk_version,
        env.iphonesimulator_sdk_version,
        IOS_DEPLOYMENT_TARGET
    );

    for target in [TARGET_DEVICE, TARGET_SIMULATOR] {
        build_ffi_for_ios_target(&ctx.repo_root, target)?;
    }

    let xcfw_path = build_xcframework(&ctx.repo_root)?;
    let report = inspect_xcframework(&xcfw_path)?;
    print_xcframework_report(&report);

    link_swift_consumers(&ctx.repo_root, &env, &xcfw_path)?;
    run_xcodebuild_device_check(&ctx.repo_root)?;
    run_simulator_xctest(&ctx.repo_root, &env)?;

    println!("\niOS XCFramework, Swift consumer link (2 platforms) & Simulator XCTest: OK");
    Ok(())
}

/// Validates presence of macOS, Xcode, iOS/Simulator SDKs, and Rust iOS targets.
pub fn discover_ios_env(
    is_macos: bool,
    installed_targets: &[String],
    xcode_version: Option<String>,
    iphoneos_sdk: Option<(PathBuf, String)>,
    iphonesim_sdk: Option<(PathBuf, String)>,
    simulator: Option<(String, String)>,
) -> Result<IosEnv, String> {
    if !is_macos {
        return Err(
            "toolchain iOS indisponível: `cargo xtask ios` requer macOS com Xcode instalado."
                .to_owned(),
        );
    }
    let xcode_ver = xcode_version.ok_or_else(|| {
        "toolchain iOS ausente: `xcodebuild` não disponível; instale Xcode e execute `xcode-select --install`."
            .to_owned()
    })?;
    for target in [TARGET_DEVICE, TARGET_SIMULATOR] {
        if !installed_targets.iter().any(|t| t == target) {
            return Err(format!(
                "toolchain iOS incompleta: target Rust `{target}` ausente. \
                 Rode `rustup target add {target}`."
            ));
        }
    }
    let (iphoneos_sdk_path, iphoneos_sdk_version) = iphoneos_sdk
        .ok_or_else(|| "SDK `iphoneos` ausente: abra o Xcode e instale o SDK iOS.".to_owned())?;
    let (iphonesimulator_sdk_path, iphonesimulator_sdk_version) =
        iphonesim_sdk.ok_or_else(|| {
            "SDK `iphonesimulator` ausente: abra o Xcode e instale o SDK iOS Simulator.".to_owned()
        })?;

    Ok(IosEnv {
        xcode_version: xcode_ver,
        iphoneos_sdk_path,
        iphonesimulator_sdk_path,
        iphoneos_sdk_version,
        iphonesimulator_sdk_version,
        simulator_udid: simulator.as_ref().map(|s| s.0.clone()),
        simulator_label: simulator.map(|s| s.1),
    })
}

fn discover_ios_env_host(installed_targets: &[String]) -> Result<IosEnv, String> {
    let is_macos = cfg!(target_os = "macos");
    let xcode_ver = query_xcode_version();
    let iphoneos_sdk = query_sdk("iphoneos");
    let iphonesim_sdk = query_sdk("iphonesimulator");
    let simulator = query_available_simulator();
    discover_ios_env(
        is_macos,
        installed_targets,
        xcode_ver,
        iphoneos_sdk,
        iphonesim_sdk,
        simulator,
    )
}

fn query_xcode_version() -> Option<String> {
    let out = Command::new("xcodebuild").arg("-version").output().ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let parts: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    if parts.is_empty() {
        None
    } else {
        Some(parts.join(" "))
    }
}

fn query_sdk(sdk: &str) -> Option<(PathBuf, String)> {
    let p_out = Command::new("xcrun")
        .args(["--sdk", sdk, "--show-sdk-path"])
        .output()
        .ok()?;
    if !p_out.status.success() {
        return None;
    }
    let v_out = Command::new("xcrun")
        .args(["--sdk", sdk, "--show-sdk-version"])
        .output()
        .ok()?;
    if !v_out.status.success() {
        return None;
    }
    let path = PathBuf::from(String::from_utf8_lossy(&p_out.stdout).trim());
    let ver = String::from_utf8_lossy(&v_out.stdout).trim().to_owned();
    if path.is_dir() && !ver.is_empty() {
        Some((path, ver))
    } else {
        None
    }
}

fn query_available_simulator() -> Option<(String, String)> {
    let out = Command::new("xcrun")
        .args(["simctl", "list", "devices", "available", "-j"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let root: serde_json::Value = serde_json::from_slice(&out.stdout).ok()?;
    let devices = root.get("devices")?.as_object()?;
    let mut candidates: Vec<(String, String, String)> = Vec::new();
    for (runtime_id, list) in devices {
        if !runtime_id.contains("SimRuntime.iOS-") {
            continue;
        }
        let Some(arr) = list.as_array() else {
            continue;
        };
        for item in arr {
            let is_avail = item
                .get("isAvailable")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false);
            let name = item
                .get("name")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("");
            let udid = item
                .get("udid")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("");
            if is_avail && name.starts_with("iPhone") && !udid.is_empty() {
                candidates.push((runtime_id.clone(), udid.to_owned(), name.to_owned()));
            }
        }
    }
    candidates.sort();
    candidates
        .pop()
        .map(|(rt, udid, name)| (udid, format!("{name} ({rt})")))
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

fn resolve_target_root(repo_root: &Path) -> PathBuf {
    std::env::var_os("CARGO_TARGET_DIR")
        .filter(|v| !v.is_empty())
        .map_or_else(|| repo_root.join("target"), PathBuf::from)
}

fn build_ffi_for_ios_target(repo_root: &Path, target: &str) -> Result<(), String> {
    println!(
        "$ IPHONEOS_DEPLOYMENT_TARGET={IOS_DEPLOYMENT_TARGET} cargo rustc -p vultus-ffi --release --target {target} --lib --crate-type staticlib"
    );
    let status = Command::new("cargo")
        .args([
            "rustc",
            "-p",
            "vultus-ffi",
            "--release",
            "--target",
            target,
            "--lib",
            "--crate-type",
            "staticlib",
        ])
        .current_dir(repo_root)
        .env("IPHONEOS_DEPLOYMENT_TARGET", IOS_DEPLOYMENT_TARGET)
        .status()
        .map_err(|e| format!("falha ao compilar `vultus-ffi` para {target}: {e}"))?;
    if !status.success() {
        return Err(format!(
            "`cargo rustc -p vultus-ffi --release --target {target} --lib --crate-type staticlib` falhou ({status})"
        ));
    }
    Ok(())
}

fn build_xcframework(repo_root: &Path) -> Result<PathBuf, String> {
    let target_root = resolve_target_root(repo_root);
    let device_lib = target_root
        .join(TARGET_DEVICE)
        .join("release")
        .join("libvultus_ffi.a");
    let sim_lib = target_root
        .join(TARGET_SIMULATOR)
        .join("release")
        .join("libvultus_ffi.a");

    for lib in [&device_lib, &sim_lib] {
        if !lib.is_file() {
            return Err(format!("staticlib iOS ausente: {}", lib.display()));
        }
    }

    let build_dir = repo_root.join("ios/build");
    let headers_dir = build_dir.join("headers");
    let xcfw_path = repo_root.join(XCFRAMEWORK_REL_PATH);

    if headers_dir.exists() {
        fs::remove_dir_all(&headers_dir)
            .map_err(|e| format!("falha ao limpar {}: {e}", headers_dir.display()))?;
    }
    if xcfw_path.exists() {
        fs::remove_dir_all(&xcfw_path)
            .map_err(|e| format!("falha ao limpar {}: {e}", xcfw_path.display()))?;
    }
    fs::create_dir_all(&headers_dir)
        .map_err(|e| format!("falha ao criar {}: {e}", headers_dir.display()))?;

    let src_header = repo_root.join("crates/vultus-ffi/include/vultus_ffi.h");
    let dst_header = headers_dir.join("vultus_ffi.h");
    fs::copy(&src_header, &dst_header).map_err(|e| {
        format!(
            "falha ao copiar {} -> {}: {e}",
            src_header.display(),
            dst_header.display()
        )
    })?;

    let modulemap = headers_dir.join("module.modulemap");
    fs::write(
        &modulemap,
        "module VultusFFI {\n    header \"vultus_ffi.h\"\n    export *\n}\n",
    )
    .map_err(|e| format!("falha ao gravar {}: {e}", modulemap.display()))?;

    println!("$ xcodebuild -create-xcframework ... -output {XCFRAMEWORK_REL_PATH}");
    let status = Command::new("xcodebuild")
        .arg("-create-xcframework")
        .arg("-library")
        .arg(&device_lib)
        .arg("-headers")
        .arg(&headers_dir)
        .arg("-library")
        .arg(&sim_lib)
        .arg("-headers")
        .arg(&headers_dir)
        .arg("-output")
        .arg(&xcfw_path)
        .current_dir(repo_root)
        .status()
        .map_err(|e| format!("falha ao executar `xcodebuild -create-xcframework`: {e}"))?;

    if !status.success() {
        return Err(format!(
            "`xcodebuild -create-xcframework` falhou ({status})"
        ));
    }

    Ok(xcfw_path)
}

#[derive(Debug, Clone)]
pub struct ArMachoSummary {
    pub object_count: usize,
    pub platforms: BTreeSet<u32>,
    pub vultus_ffi_minos: Option<(u32, u32)>,
}

/// Inspects an `XCFramework` (`Info.plist`, forbidden artifacts, Mach-O platforms, symbols, LTO).
pub fn inspect_xcframework(xcfw_path: &Path) -> Result<XcframeworkInspectionReport, String> {
    if !xcfw_path.is_dir() {
        return Err(format!(
            "XCFramework não encontrado em `{}`",
            xcfw_path.display()
        ));
    }

    let plist_path = xcfw_path.join("Info.plist");
    if !plist_path.is_file() {
        return Err(format!(
            "Info.plist ausente no XCFramework `{}`",
            xcfw_path.display()
        ));
    }

    let plist = parse_info_plist(&plist_path)?;
    if plist.package_type != "XFWK" {
        return Err(format!(
            "CFBundlePackageType inválido em `{}`: `{}` (esperado `XFWK`)",
            plist_path.display(),
            plist.package_type
        ));
    }

    verify_no_forbidden_files_in_xcframework(xcfw_path)?;

    let device_entry = plist
        .available_libraries
        .iter()
        .find(|l| l.supported_platform == "ios" && l.supported_platform_variant.is_none())
        .ok_or_else(|| {
            format!(
                "XCFramework inválido `{}`: variante `ios` (device) ausente em Info.plist",
                xcfw_path.display()
            )
        })?;

    let sim_entry = plist
        .available_libraries
        .iter()
        .find(|l| {
            l.supported_platform == "ios"
                && l.supported_platform_variant.as_deref() == Some("simulator")
        })
        .ok_or_else(|| {
            format!(
                "XCFramework inválido `{}`: variante `ios-simulator` ausente em Info.plist",
                xcfw_path.display()
            )
        })?;

    let device = inspect_variant(xcfw_path, device_entry, PLATFORM_IOS, "device")?;
    let simulator = inspect_variant(xcfw_path, sim_entry, PLATFORM_IOSSIMULATOR, "simulator")?;
    let total_bytes = dir_size_bytes(xcfw_path)?;

    Ok(XcframeworkInspectionReport {
        total_bytes,
        device,
        simulator,
    })
}

fn inspect_variant(
    xcfw_path: &Path,
    entry: &AvailableLibraryJson,
    expected_platform: u32,
    role_label: &str,
) -> Result<VariantMetrics, String> {
    if !entry.supported_architectures.iter().any(|a| a == "arm64") {
        return Err(format!(
            "variante `{}` ({role_label}) sem arquitetura `arm64`: {:?}",
            entry.library_identifier, entry.supported_architectures
        ));
    }

    let variant_dir = xcfw_path.join(&entry.library_identifier);
    if !variant_dir.is_dir() {
        return Err(format!(
            "diretório da variante `{}` ausente em `{}`",
            entry.library_identifier,
            xcfw_path.display()
        ));
    }

    let lib_path = variant_dir.join(&entry.library_path);
    if !lib_path.is_file() {
        return Err(format!(
            "biblioteca da variante `{}` ausente em `{}`",
            entry.library_identifier,
            lib_path.display()
        ));
    }

    let headers_dir = variant_dir.join(&entry.headers_path);
    for required_hdr in ["vultus_ffi.h", "module.modulemap"] {
        let p = headers_dir.join(required_hdr);
        if !p.is_file() {
            return Err(format!(
                "header obrigatório `{required_hdr}` ausente na variante `{}`",
                entry.library_identifier
            ));
        }
    }

    let bytes =
        fs::read(&lib_path).map_err(|e| format!("falha ao ler `{}`: {e}", lib_path.display()))?;
    let static_lib_bytes = u64::try_from(bytes.len()).unwrap_or(u64::MAX);

    let summary = inspect_ar_macho_platforms(&bytes)?;
    if summary.object_count == 0 || summary.platforms.is_empty() {
        return Err(format!(
            "arquivo estático `{}` sem objetos Mach-O com versão de plataforma",
            lib_path.display()
        ));
    }

    for &plat in &summary.platforms {
        if plat != expected_platform {
            return Err(format!(
                "plataforma Mach-O incorreta em `{}` ({role_label}): esperado {} ({}), obtido {} ({})",
                entry.library_identifier,
                platform_name(expected_platform),
                expected_platform,
                platform_name(plat),
                plat
            ));
        }
    }

    let (maj, min) = summary.vultus_ffi_minos.ok_or_else(|| {
        format!(
            "objeto `vultus_ffi` com LC_BUILD_VERSION ausente em `{}`",
            entry.library_identifier
        )
    })?;
    if maj != EXPECTED_MINOS_MAJOR {
        return Err(format!(
            "versão mínima iOS inesperada em `{}`: {maj}.{min}, esperado {EXPECTED_MINOS_MAJOR}.x",
            entry.library_identifier
        ));
    }

    verify_otool_archive_platform(&lib_path, expected_platform, &entry.library_identifier)?;
    verify_staticlib_symbols_and_markers(&lib_path, &bytes, &entry.library_identifier)?;

    Ok(VariantMetrics {
        identifier: entry.library_identifier.clone(),
        static_lib_bytes,
        platform: expected_platform,
        minos_major: maj,
        minos_minor: min,
        object_count: summary.object_count,
    })
}

fn parse_info_plist(plist_path: &Path) -> Result<InfoPlistJson, String> {
    let out = Command::new("plutil")
        .args(["-convert", "json", "-o", "-"])
        .arg(plist_path)
        .output()
        .map_err(|e| format!("falha ao executar `plutil`: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "`plutil -convert json` falhou para `{}` ({})",
            plist_path.display(),
            out.status
        ));
    }
    serde_json::from_slice(&out.stdout)
        .map_err(|e| format!("Info.plist inválido em `{}`: {e}", plist_path.display()))
}

fn verify_no_forbidden_files_in_xcframework(dir: &Path) -> Result<(), String> {
    let mut stack = vec![dir.to_path_buf()];
    while let Some(cur) = stack.pop() {
        let entries =
            fs::read_dir(&cur).map_err(|e| format!("falha ao listar `{}`: {e}", cur.display()))?;
        for entry in entries {
            let entry = entry.map_err(|e| format!("falha ao ler entrada: {e}"))?;
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
            if path.is_dir() {
                if name == "fixtures" {
                    return Err(format!(
                        "diretório de fixtures proibido no XCFramework: `{}`",
                        path.display()
                    ));
                }
                stack.push(path);
                continue;
            }
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .map(str::to_ascii_lowercase);
            if matches!(
                ext.as_deref(),
                Some("onnx" | "tflite" | "ort" | "param" | "jpg" | "jpeg" | "png")
            ) {
                return Err(format!(
                    "arquivo proibido (peso ou fixture) encontrado no XCFramework: `{}`",
                    path.display()
                ));
            }
            if name.contains("onnxruntime") || name.contains("sface") {
                return Err(format!(
                    "artefato proibido encontrado no XCFramework: `{}`",
                    path.display()
                ));
            }
        }
    }
    Ok(())
}

/// Parses BSD `ar` members and inspects each arm64 Mach-O `LC_BUILD_VERSION` (`platform`, `minos`).
pub fn inspect_ar_macho_platforms(ar_bytes: &[u8]) -> Result<ArMachoSummary, String> {
    if ar_bytes.get(..8) != Some(b"!<arch>\n") {
        return Err("assinatura `!<arch>\\n` ausente no arquivo estático".to_owned());
    }
    let mut cursor = 8_usize;
    let mut object_count = 0_usize;
    let mut platforms = BTreeSet::new();
    let mut vultus_ffi_minos = None;

    while cursor < ar_bytes.len() {
        let header = ar_bytes
            .get(cursor..cursor + 60)
            .ok_or_else(|| "cabeçalho `ar` truncado".to_owned())?;
        let name_field = String::from_utf8_lossy(header.get(..16).unwrap_or(&[]));
        let size_field = String::from_utf8_lossy(header.get(48..58).unwrap_or(&[]));
        let size: usize = size_field
            .trim()
            .parse()
            .map_err(|_| format!("tamanho de membro `ar` inválido: `{size_field}`"))?;

        let payload_start = cursor + 60;
        let payload_end = payload_start
            .checked_add(size)
            .ok_or_else(|| "overflow em membro `ar`".to_owned())?;
        let payload = ar_bytes
            .get(payload_start..payload_end)
            .ok_or_else(|| "payload de membro `ar` truncado".to_owned())?;

        let (member_name, data) = if let Some(rest) = name_field.trim().strip_prefix("#1/") {
            let name_len: usize = rest
                .parse()
                .map_err(|_| format!("long name `ar` inválido: `{name_field}`"))?;
            let n_slice = payload.get(..name_len).unwrap_or(&[]);
            let d_slice = payload.get(name_len..).unwrap_or(&[]);
            (
                String::from_utf8_lossy(n_slice)
                    .trim_end_matches('\0')
                    .to_owned(),
                d_slice,
            )
        } else {
            (name_field.trim().to_owned(), payload)
        };

        if !member_name.starts_with("__.SYMDEF")
            && data.get(..4) == Some(&0xFEED_FACF_u32.to_le_bytes())
        {
            object_count += 1;
            if let Some((plat, maj, patch_minor)) = parse_macho64_build_version(data)? {
                platforms.insert(plat);
                if member_name.starts_with("vultus_ffi") {
                    vultus_ffi_minos = Some((maj, patch_minor));
                }
            }
        }

        cursor = payload_end + (payload_end % 2);
    }

    Ok(ArMachoSummary {
        object_count,
        platforms,
        vultus_ffi_minos,
    })
}

fn parse_macho64_build_version(obj: &[u8]) -> Result<Option<(u32, u32, u32)>, String> {
    let magic = read_u32_le(obj, 0)?;
    if magic != 0xFEED_FACF {
        return Err(format!("magic Mach-O64 inesperado: 0x{magic:08x}"));
    }
    let cputype = read_u32_le(obj, 4)?;
    if cputype != 0x0100_000C {
        return Err(format!(
            "cputype Mach-O inesperado: 0x{cputype:08x} (esperado ARM64 0x0100000c)"
        ));
    }
    let ncmds = read_u32_le(obj, 16)?;
    let mut offset = 32_usize;
    for _ in 0..ncmds {
        let cmd = read_u32_le(obj, offset)?;
        let cmdsize = usize::try_from(read_u32_le(obj, offset + 4)?)
            .map_err(|_| "cmdsize excede usize".to_owned())?;
        if cmdsize < 8 {
            return Err("load command Mach-O inválido (cmdsize < 8)".to_owned());
        }
        if cmd == 0x32 {
            let platform = read_u32_le(obj, offset + 8)?;
            let minos = read_u32_le(obj, offset + 12)?;
            let major = (minos >> 16) & 0xFFFF;
            let patch_minor = (minos >> 8) & 0xFF;
            return Ok(Some((platform, major, patch_minor)));
        }
        if cmd == 0x25 {
            // LC_VERSION_MIN_IPHONEOS (used by some prebuilt rust-std objects on device)
            let version = read_u32_le(obj, offset + 8)?;
            let major = (version >> 16) & 0xFFFF;
            let patch_minor = (version >> 8) & 0xFF;
            return Ok(Some((PLATFORM_IOS, major, patch_minor)));
        }
        offset = offset
            .checked_add(cmdsize)
            .ok_or_else(|| "overflow em load commands Mach-O".to_owned())?;
    }
    Ok(None)
}

fn read_u32_le(bytes: &[u8], offset: usize) -> Result<u32, String> {
    let slice = bytes
        .get(offset..offset + 4)
        .ok_or_else(|| "leitura u32 fora dos limites Mach-O".to_owned())?;
    let arr: [u8; 4] = slice
        .try_into()
        .map_err(|_| "slice inválido para u32".to_owned())?;
    Ok(u32::from_le_bytes(arr))
}

fn platform_name(platform: u32) -> &'static str {
    match platform {
        PLATFORM_IOS => "IOS",
        PLATFORM_IOSSIMULATOR => "IOSSIMULATOR",
        1 => "MACOS",
        _ => "UNKNOWN",
    }
}

fn verify_otool_archive_platform(
    archive_path: &Path,
    expected_platform: u32,
    label: &str,
) -> Result<(), String> {
    let out = Command::new("otool")
        .args(["-l"])
        .arg(archive_path)
        .output()
        .map_err(|e| format!("falha ao executar `otool -l`: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "`otool -l {}` falhou ({})",
            archive_path.display(),
            out.status
        ));
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let expected_line = format!("platform {expected_platform}");
    let opposite_line = if expected_platform == PLATFORM_IOS {
        format!("platform {PLATFORM_IOSSIMULATOR}")
    } else {
        format!("platform {PLATFORM_IOS}")
    };
    let has_expected = text.lines().any(|l| l.trim() == expected_line);
    let has_opposite = text.lines().any(|l| l.trim() == opposite_line);
    if !has_expected || has_opposite {
        return Err(format!(
            "`otool -l` detectou plataforma inconsistente em `{label}` (esperado `{expected_line}`)"
        ));
    }
    Ok(())
}

fn verify_vtool_platform(
    binary_path: &Path,
    expected_platform: u32,
    label: &str,
) -> Result<(), String> {
    let out = Command::new("xcrun")
        .args(["vtool", "-show-build"])
        .arg(binary_path)
        .output()
        .map_err(|e| format!("falha ao executar `xcrun vtool`: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "`xcrun vtool -show-build {}` falhou ({})",
            binary_path.display(),
            out.status
        ));
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let expected_line = format!("platform {}", platform_name(expected_platform));
    let opposite_line = if expected_platform == PLATFORM_IOS {
        "platform IOSSIMULATOR"
    } else {
        "platform IOS"
    };
    let has_expected = text.lines().any(|l| l.trim() == expected_line);
    let has_opposite = text.lines().any(|l| l.trim() == opposite_line);
    if !has_expected || has_opposite {
        return Err(format!(
            "`vtool` detectou plataforma inconsistente em `{label}` (esperado `{expected_line}`)"
        ));
    }
    Ok(())
}

fn verify_staticlib_symbols_and_markers(
    lib_path: &Path,
    raw_bytes: &[u8],
    label: &str,
) -> Result<(), String> {
    let nm_out = Command::new("nm")
        .args(["-gU", "--no-llvm-bc"])
        .arg(lib_path)
        .output()
        .map_err(|e| format!("falha ao executar `nm` em `{}`: {e}", lib_path.display()))?;
    if !nm_out.status.success() {
        return Err(format!(
            "`nm` falhou em `{}` ({})",
            lib_path.display(),
            nm_out.status
        ));
    }
    let nm_text = String::from_utf8_lossy(&nm_out.stdout);
    for sym in REQUIRED_C_SYMBOLS {
        if !nm_text.lines().any(|l| l.ends_with(sym)) {
            return Err(format!(
                "símbolo C ABI obrigatório `{sym}` ausente em `{label}`"
            ));
        }
    }
    for forbidden in FORBIDDEN_SYMBOLS_SUBSTRINGS {
        if nm_text.contains(forbidden) {
            return Err(format!(
                "símbolo proibido `{forbidden}` encontrado em `{label}`"
            ));
        }
    }

    let bf_marker = b"tract BlazeFace";
    if !raw_bytes.windows(bf_marker.len()).any(|w| w == bf_marker) {
        return Err(format!(
            "runtime `tract BlazeFace` não alcançável após LTO em `{label}`"
        ));
    }
    for forbidden in FORBIDDEN_MARKER_BYTES {
        if raw_bytes.windows(forbidden.len()).any(|w| w == *forbidden) {
            return Err(format!(
                "marcador proibido `{}` encontrado em `{label}`",
                String::from_utf8_lossy(forbidden)
            ));
        }
    }
    Ok(())
}

fn link_swift_consumers(repo_root: &Path, env: &IosEnv, xcfw_path: &Path) -> Result<(), String> {
    let cases = [
        (
            "iphoneos",
            &env.iphoneos_sdk_path,
            format!("arm64-apple-ios{IOS_DEPLOYMENT_TARGET}"),
            xcfw_path.join("ios-arm64"),
            repo_root.join("ios/build/consumer-iphoneos"),
            PLATFORM_IOS,
        ),
        (
            "iphonesimulator",
            &env.iphonesimulator_sdk_path,
            format!("arm64-apple-ios{IOS_DEPLOYMENT_TARGET}-simulator"),
            xcfw_path.join("ios-arm64-simulator"),
            repo_root.join("ios/build/consumer-iphonesimulator"),
            PLATFORM_IOSSIMULATOR,
        ),
    ];

    for (sdk_name, sdk_path, target_triple, slice_dir, out_bin, expected_plat) in cases {
        link_single_swift_consumer(
            repo_root,
            sdk_name,
            sdk_path,
            &target_triple,
            &slice_dir,
            &out_bin,
            expected_plat,
        )?;
    }
    Ok(())
}

fn link_single_swift_consumer(
    repo_root: &Path,
    sdk_name: &str,
    sdk_path: &Path,
    target_triple: &str,
    slice_dir: &Path,
    out_bin: &Path,
    expected_plat: u32,
) -> Result<(), String> {
    let sdk_swift = repo_root.join("ios/Sources/VultusSDK/VultusSDK.swift");
    let sample_swift = repo_root.join("ios/ConsumerSample/main.swift");
    let headers_dir = slice_dir.join("Headers");
    let modulemap = headers_dir.join("module.modulemap");
    let static_lib = slice_dir.join("libvultus_ffi.a");
    let stage_dir = repo_root
        .join("ios/build")
        .join(format!("consumer-obj-{sdk_name}"));
    fs::create_dir_all(&stage_dir)
        .map_err(|e| format!("falha ao criar `{}`: {e}", stage_dir.display()))?;
    let sdk_obj = stage_dir.join("VultusSDK.o");
    let sdk_mod = stage_dir.join("VultusSDK.swiftmodule");

    println!(
        "$ xcrun --sdk {sdk_name} swiftc -O -emit-module -module-name VultusSDK -target {target_triple}"
    );
    let sdk_status = Command::new("xcrun")
        .args([
            "--sdk",
            sdk_name,
            "swiftc",
            "-O",
            "-parse-as-library",
            "-emit-module",
            "-emit-object",
            "-module-name",
            "VultusSDK",
            "-target",
            target_triple,
        ])
        .arg("-sdk")
        .arg(sdk_path)
        .arg("-I")
        .arg(&headers_dir)
        .arg("-Xcc")
        .arg(format!("-fmodule-map-file={}", modulemap.display()))
        .arg(&sdk_swift)
        .arg("-o")
        .arg(&sdk_obj)
        .arg("-emit-module-path")
        .arg(&sdk_mod)
        .current_dir(repo_root)
        .status()
        .map_err(|e| format!("falha ao compilar módulo Swift VultusSDK ({sdk_name}): {e}"))?;
    if !sdk_status.success() {
        return Err(format!(
            "falha ao compilar módulo Swift VultusSDK para {sdk_name} ({sdk_status})"
        ));
    }

    println!(
        "$ xcrun --sdk {sdk_name} swiftc -O -target {target_triple} ConsumerSample -> {}",
        out_bin.display()
    );
    let status = Command::new("xcrun")
        .args([
            "--sdk",
            sdk_name,
            "swiftc",
            "-O",
            "-parse-as-library",
            "-target",
            target_triple,
        ])
        .arg("-sdk")
        .arg(sdk_path)
        .arg("-I")
        .arg(&stage_dir)
        .arg("-I")
        .arg(&headers_dir)
        .arg("-Xcc")
        .arg(format!("-fmodule-map-file={}", modulemap.display()))
        .arg(&sample_swift)
        .arg(&sdk_obj)
        .arg(&static_lib)
        .arg("-o")
        .arg(out_bin)
        .current_dir(repo_root)
        .status()
        .map_err(|e| format!("falha ao linkar consumidor Swift ({sdk_name}): {e}"))?;
    if !status.success() {
        return Err(format!(
            "falha ao compilar/linkar consumidor Swift para {sdk_name} ({status})"
        ));
    }

    verify_vtool_platform(out_bin, expected_plat, sdk_name)?;
    verify_otool_dependencies(out_bin, sdk_name)
}

fn verify_otool_dependencies(bin_path: &Path, label: &str) -> Result<(), String> {
    let out = Command::new("otool")
        .args(["-L"])
        .arg(bin_path)
        .output()
        .map_err(|e| format!("falha ao executar `otool -L`: {e}"))?;
    if !out.status.success() {
        return Err(format!("`otool -L` falhou para `{label}` ({})", out.status));
    }
    let text = String::from_utf8_lossy(&out.stdout);
    for forbidden in FORBIDDEN_LINKED_DYLIBS {
        if text.contains(forbidden) {
            return Err(format!(
                "dependência dinâmica proibida `{forbidden}` encontrada em `{label}`"
            ));
        }
    }
    for line in text.lines().skip(1) {
        let dep = line.trim();
        if dep.is_empty() {
            continue;
        }
        if !dep.starts_with("/System/Library/") && !dep.starts_with("/usr/lib/") {
            return Err(format!(
                "dependência não-sistema inesperada em `{label}`: `{dep}`"
            ));
        }
    }
    Ok(())
}

fn run_xcodebuild_device_check(repo_root: &Path) -> Result<(), String> {
    let ios_dir = repo_root.join("ios");
    let derived = ios_dir.join("build/DerivedData");
    println!(
        "$ xcodebuild build -scheme VultusSDK -destination 'generic/platform=iOS' CODE_SIGNING_ALLOWED=NO"
    );
    let status = Command::new("xcodebuild")
        .args([
            "build",
            "-scheme",
            "VultusSDK",
            "-destination",
            "generic/platform=iOS",
            "-derivedDataPath",
        ])
        .arg(&derived)
        .arg("CODE_SIGNING_ALLOWED=NO")
        .current_dir(&ios_dir)
        .status()
        .map_err(|e| format!("falha ao executar `xcodebuild build` para device: {e}"))?;
    if !status.success() {
        return Err(format!(
            "`xcodebuild build` (generic/platform=iOS) falhou ({status})"
        ));
    }
    Ok(())
}

fn run_simulator_xctest(repo_root: &Path, env: &IosEnv) -> Result<(), String> {
    let (Some(udid), Some(sim_label)) = (&env.simulator_udid, &env.simulator_label) else {
        return Err(
            "runtime de simulador iOS ausente (`xcrun simctl list devices available`): impossível executar testes no simulador."
                .to_owned(),
        );
    };

    let staging = TempDirGuard::create("vultus-ios-test-fixtures")?;
    prepare_simulator_test_staging(repo_root, &staging.path)?;

    let ios_dir = repo_root.join("ios");
    let derived = ios_dir.join("build/DerivedData");
    let destination = format!("platform=iOS Simulator,id={udid}");
    println!("$ xcodebuild test -scheme VultusSDK -destination '{destination}' # {sim_label}");

    let out = Command::new("xcodebuild")
        .args([
            "test",
            "-scheme",
            "VultusSDK",
            "-destination",
            &destination,
            "-derivedDataPath",
        ])
        .arg(&derived)
        .arg("CODE_SIGNING_ALLOWED=NO")
        .env("TEST_RUNNER_VULTUS_TEST_DIR", &staging.path)
        .current_dir(&ios_dir)
        .output()
        .map_err(|e| format!("falha ao executar `xcodebuild test`: {e}"))?;

    let stdout_str = String::from_utf8_lossy(&out.stdout);
    let stderr_str = String::from_utf8_lossy(&out.stderr);
    if !out.status.success() {
        eprintln!("{stdout_str}");
        eprintln!("{stderr_str}");
        return Err(format!(
            "`xcodebuild test` no simulador falhou ({})",
            out.status
        ));
    }

    let has_skipped_case = stdout_str
        .lines()
        .any(|l| l.contains("Test Case") && l.to_ascii_lowercase().contains("skipped"));
    if has_skipped_case {
        return Err(
            "suíte Swift no simulador reportou casos de teste pulados (`skipped`)".to_owned(),
        );
    }
    if !stdout_str.contains("Executed 7 tests, with 0 failures") {
        eprintln!("{stdout_str}");
        return Err(
            "saída de `xcodebuild test` não confirmou `Executed 7 tests, with 0 failures`"
                .to_owned(),
        );
    }
    for line in stdout_str.lines() {
        if line.contains("Test Case")
            || line.contains("Executed ")
            || line.contains("TEST SUCCEEDED")
        {
            println!("  {line}");
        }
    }
    Ok(())
}

fn prepare_simulator_test_staging(repo_root: &Path, staging_dir: &Path) -> Result<(), String> {
    let resolved_bf = resolve_model_artifact(repo_root, "blazeface-short-range-onnx")?;
    if !resolved_bf.path.is_file() {
        return Err(format!(
            "modelo BlazeFace ausente em `{}`; rode `cargo xtask fetch-models && cargo xtask convert-models`.",
            resolved_bf.path.display()
        ));
    }
    let actual_bf_sha = sha256_file_hex(&resolved_bf.path)?;
    if actual_bf_sha != resolved_bf.sha256_hex {
        return Err(format!(
            "SHA-256 divergente para BlazeFace: esperado {}, obtido {actual_bf_sha}",
            resolved_bf.sha256_hex
        ));
    }

    let fixture_src = repo_root.join(FIXTURE_ID01_REL_PATH);
    if !fixture_src.is_file() {
        return Err(format!(
            "fixture facial ausente em `{}`; rode `cargo xtask fetch-fixtures`",
            fixture_src.display()
        ));
    }
    let actual_fix_sha = sha256_file_hex(&fixture_src)?;
    if actual_fix_sha != FIXTURE_ID01_SHA256 {
        return Err(format!(
            "SHA-256 divergente para `{FIXTURE_ID01_REL_PATH}`: esperado {FIXTURE_ID01_SHA256}, obtido {actual_fix_sha}"
        ));
    }

    fs::copy(
        &resolved_bf.path,
        staging_dir.join("blaze_face_short_range.onnx"),
    )
    .map_err(|e| format!("falha ao provisionar modelo para testes: {e}"))?;
    fs::copy(&fixture_src, staging_dir.join("id01_a.jpg"))
        .map_err(|e| format!("falha ao provisionar fixture para testes: {e}"))?;

    let dyn_img = image::open(&fixture_src)
        .map_err(|e| format!("falha ao decodificar `{}`: {e}", fixture_src.display()))?;
    let rgb_img = dyn_img.to_rgb8();
    let (fw, fh) = rgb_img.dimensions();
    let raw_rgb = rgb_img.into_raw();
    fs::write(staging_dir.join("id01_a_400x614_rgb8.bin"), &raw_rgb)
        .map_err(|e| format!("falha ao gravar RGB8 de referência: {e}"))?;

    let bf_id = ModelId::new("blazeface-short-range", "v1").map_err(|e| e.to_string())?;
    let bf_sha_bytes = parse_sha256_bytes(&resolved_bf.sha256_hex)?;
    let bf_desc = ModelDescriptor::new(
        bf_id,
        ModelTask::FaceDetection,
        bf_sha_bytes,
        BLAZEFACE_INPUT_SIZE,
        BLAZEFACE_INPUT_SIZE,
    )
    .map_err(|e| e.to_string())?;
    let detector =
        TractBlazeFaceDetector::load(&resolved_bf.path, bf_desc, ThreadConfig::SingleThread)
            .map_err(|e| e.to_string())?;

    let id01_frame = FrameRef::from_planes(
        fw,
        fh,
        PixelFormat::Rgb8,
        FramePlanes::Packed {
            data: &raw_rgb,
            row_stride: usize::try_from(fw).unwrap_or(0) * 3,
        },
        Rotation::Deg0,
        1,
    )
    .map_err(|e| e.to_string())?;
    let id01_raw = run_rust_reference_frame(&detector, &id01_frame)?;

    let synthetic_nv12 = compute_synthetic_nv12_ref(&detector)?;
    let asym_ref = compute_asymmetric_orientation_ref(&detector)?;

    let report = RustReferenceReport {
        blazeface_sha256: resolved_bf.sha256_hex,
        fixture_sha256: FIXTURE_ID01_SHA256.to_owned(),
        id01_raw,
        synthetic_nv12,
        orientation_upright_digest: asym_ref.tensor_digest_fnv1a,
        orientation_upright_width: asym_ref.upright_width,
        orientation_upright_height: asym_ref.upright_height,
    };

    let json = serde_json::to_string_pretty(&report)
        .map_err(|e| format!("falha ao serializar referência Rust: {e}"))?;
    fs::write(staging_dir.join("rust_reference.json"), json)
        .map_err(|e| format!("falha ao gravar rust_reference.json: {e}"))?;
    Ok(())
}

fn compute_synthetic_nv12_ref(
    detector: &TractBlazeFaceDetector,
) -> Result<ReferenceOutcome, String> {
    let sw = 320_usize;
    let sh = 240_usize;
    let mut y_buf = vec![0_u8; sw * sh];
    for row in 0..sh {
        for col in 0..sw {
            if let Some(slot) = y_buf.get_mut(row * sw + col) {
                *slot = u8::try_from((row * 3 + col * 5) & 0xFF).unwrap_or(0);
            }
        }
    }
    let mut uv_buf = vec![0_u8; sw * (sh / 2)];
    for row in 0..(sh / 2) {
        for col in 0..sw {
            if let Some(slot) = uv_buf.get_mut(row * sw + col) {
                *slot = u8::try_from((row * 7 + col * 11 + 64) & 0xFF).unwrap_or(0);
            }
        }
    }
    let nv12_frame = FrameRef::from_planes(
        u32::try_from(sw).unwrap_or(0),
        u32::try_from(sh).unwrap_or(0),
        PixelFormat::Nv12,
        FramePlanes::SemiPlanar {
            y: &y_buf,
            y_stride: sw,
            uv: &uv_buf,
            uv_stride: sw,
        },
        Rotation::Deg90,
        123_456,
    )
    .map_err(|e| e.to_string())?
    .with_orientation(FrameOrientation::new(Rotation::Deg90, true))
    .with_yuv_range(YuvRange::Full);
    run_rust_reference_frame(detector, &nv12_frame)
}

fn compute_asymmetric_orientation_ref(
    detector: &TractBlazeFaceDetector,
) -> Result<ReferenceOutcome, String> {
    let ow = 128_usize;
    let oh = 96_usize;
    let mut asym = vec![16_u8; ow * oh * 3];
    for y in 0..oh {
        for x in 0..ow {
            let idx = (y * ow + x) * 3;
            if let Some(s) = asym.get_mut(idx..idx + 3) {
                s[0] = u8::try_from((x * 17 + y * 5) % 200).unwrap_or(0);
                s[1] = u8::try_from((x * 3 + y * 29) % 200).unwrap_or(0);
                s[2] = 40;
            }
        }
    }
    for y in 1..3 {
        for x in 2..4 {
            let idx = (y * ow + x) * 3;
            if let Some(s) = asym.get_mut(idx..idx + 3) {
                s[0] = 250;
                s[1] = 20;
                s[2] = 20;
            }
        }
    }
    let asym_frame = FrameRef::from_planes(
        u32::try_from(ow).unwrap_or(0),
        u32::try_from(oh).unwrap_or(0),
        PixelFormat::Rgb8,
        FramePlanes::Packed {
            data: &asym,
            row_stride: ow * 3,
        },
        Rotation::Deg0,
        1,
    )
    .map_err(|e| e.to_string())?;
    run_rust_reference_frame(detector, &asym_frame)
}

fn run_rust_reference_frame(
    detector: &TractBlazeFaceDetector,
    frame: &FrameRef<'_>,
) -> Result<ReferenceOutcome, String> {
    let mut frame_scratch = FrameScratch::new();
    let mut bf_scratch = vultus_infer::blazeface::BlazeFaceScratch::new();
    let _tf = preprocess_letterbox_nchw_into(
        frame,
        BLAZEFACE_INPUT_SIZE,
        BLAZEFACE_INPUT_SIZE,
        ChannelOrder::Rgb,
        Normalization::MinusOneToOne,
        detector.descriptor().id(),
        &mut frame_scratch.detector_nchw,
    )
    .map_err(|e| e.to_string())?;

    let tensor_len = u32::try_from(frame_scratch.detector_nchw.len()).unwrap_or(u32::MAX);
    let tensor_digest_fnv1a = fnv1a_f32_slice(&frame_scratch.detector_nchw);
    let faces = detector
        .detect_with_keypoints_with_scratch(frame, &mut frame_scratch, &mut bf_scratch)
        .map_err(|e| e.to_string())?;
    let (upright_width, upright_height) = frame.upright_dimensions();
    let faces_detected = u32::try_from(faces.len()).unwrap_or(u32::MAX);

    if let Some(top) = faces.first() {
        let bbox = top.detection.bbox();
        Ok(ReferenceOutcome {
            upright_width,
            upright_height,
            tensor_len,
            tensor_digest_fnv1a,
            faces_detected,
            top_bbox_x: bbox.x(),
            top_bbox_y: bbox.y(),
            top_bbox_w: bbox.width(),
            top_bbox_h: bbox.height(),
            top_confidence: top.detection.confidence().value(),
            embedding_len: 0,
            embedding_digest_fnv1a: 0,
        })
    } else {
        Ok(ReferenceOutcome {
            upright_width,
            upright_height,
            tensor_len,
            tensor_digest_fnv1a,
            faces_detected: 0,
            top_bbox_x: 0.0,
            top_bbox_y: 0.0,
            top_bbox_w: 0.0,
            top_bbox_h: 0.0,
            top_confidence: 0.0,
            embedding_len: 0,
            embedding_digest_fnv1a: 0,
        })
    }
}

fn fnv1a_f32_slice(values: &[f32]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &v in values {
        for b in v.to_le_bytes() {
            hash ^= u64::from(b);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
    }
    hash
}

fn sha256_file_hex(path: &Path) -> Result<String, String> {
    let mut file =
        File::open(path).map_err(|e| format!("falha ao abrir {}: {e}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = [0_u8; 16 * 1024];
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| format!("falha ao ler {}: {e}", path.display()))?;
        if n == 0 {
            break;
        }
        if let Some(chunk) = buf.get(..n) {
            hasher.update(chunk);
        }
    }
    let digest: [u8; 32] = hasher.finalize().into();
    let mut out = String::with_capacity(64);
    for b in digest {
        let _ = write!(out, "{b:02x}");
    }
    Ok(out)
}

fn parse_sha256_bytes(hex: &str) -> Result<[u8; 32], String> {
    let trimmed = hex.trim();
    if trimmed.len() != 64 {
        return Err("SHA-256 deve ter 64 caracteres".to_owned());
    }
    let mut out = [0_u8; 32];
    for (i, slot) in out.iter_mut().enumerate() {
        let hi = trimmed
            .as_bytes()
            .get(i * 2)
            .copied()
            .and_then(hex_nibble)
            .ok_or_else(|| "hex inválido".to_owned())?;
        let lo = trimmed
            .as_bytes()
            .get(i * 2 + 1)
            .copied()
            .and_then(hex_nibble)
            .ok_or_else(|| "hex inválido".to_owned())?;
        *slot = (hi << 4) | lo;
    }
    Ok(out)
}

const fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn dir_size_bytes(dir: &Path) -> Result<u64, String> {
    let mut total = 0_u64;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(cur) = stack.pop() {
        let entries =
            fs::read_dir(&cur).map_err(|e| format!("falha ao listar `{}`: {e}", cur.display()))?;
        for entry in entries {
            let entry = entry.map_err(|e| format!("falha ao ler entrada: {e}"))?;
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else {
                let len = fs::metadata(&path)
                    .map_err(|e| format!("falha ao medir `{}`: {e}", path.display()))?
                    .len();
                total = total.saturating_add(len);
            }
        }
    }
    Ok(total)
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<(), String> {
    fs::create_dir_all(dst).map_err(|e| format!("falha ao criar `{}`: {e}", dst.display()))?;
    let entries =
        fs::read_dir(src).map_err(|e| format!("falha ao listar `{}`: {e}", src.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("falha ao ler entrada: {e}"))?;
        let src_path = entry.path();
        let dst_path = dst.join(entry.file_name());
        if src_path.is_dir() {
            copy_dir_recursive(&src_path, &dst_path)?;
        } else {
            fs::copy(&src_path, &dst_path).map_err(|e| {
                format!(
                    "falha ao copiar `{}` -> `{}`: {e}",
                    src_path.display(),
                    dst_path.display()
                )
            })?;
        }
    }
    Ok(())
}

fn print_xcframework_report(report: &XcframeworkInspectionReport) {
    println!("\n=== Vultus iOS XCFramework Inspection ===");
    println!(
        "XCFramework total: {} B ({:.2} MiB)",
        report.total_bytes,
        bytes_to_mib(report.total_bytes)
    );
    println!(
        "  {:<20}: lib={} B ({:.2} MiB), platform={} ({}), minos={}.{}, objects={}",
        report.device.identifier,
        report.device.static_lib_bytes,
        bytes_to_mib(report.device.static_lib_bytes),
        platform_name(report.device.platform),
        report.device.platform,
        report.device.minos_major,
        report.device.minos_minor,
        report.device.object_count
    );
    println!(
        "  {:<20}: lib={} B ({:.2} MiB), platform={} ({}), minos={}.{}, objects={}",
        report.simulator.identifier,
        report.simulator.static_lib_bytes,
        bytes_to_mib(report.simulator.static_lib_bytes),
        platform_name(report.simulator.platform),
        report.simulator.platform,
        report.simulator.minos_major,
        report.simulator.minos_minor,
        report.simulator.object_count
    );
}

fn bytes_to_mib(bytes: u64) -> f64 {
    #[allow(clippy::cast_precision_loss)]
    let f = bytes as f64;
    f / (1024.0 * 1024.0)
}

/// Runs negative proofs in disposable temporary copies and re-verifies the intact `XCFramework` (`AC4`).
pub fn run_ios_selftest(ctx: &GateCtx) -> Result<(), String> {
    let xcfw_path = ctx.repo_root.join(XCFRAMEWORK_REL_PATH);
    if !xcfw_path.is_dir() {
        return Err(format!(
            "XCFramework não encontrado em `{}`; rode `cargo xtask ios` antes de `--selftest`.",
            xcfw_path.display()
        ));
    }

    let temp = TempDirGuard::create("vultus-ios-selftest")?;
    let installed_targets = list_rustup_targets()?;

    // N1: Diagnóstico de pré-requisitos ausentes (não-macOS e target Rust ausente)
    let err_non_mac = discover_ios_env(false, &installed_targets, None, None, None, None)
        .err()
        .ok_or_else(|| "N1a: esperado erro fora do macOS".to_owned())?;
    if !err_non_mac.contains("macOS") {
        return Err(format!("N1a: diagnóstico inesperado: {err_non_mac}"));
    }
    let only_host = vec!["aarch64-apple-darwin".to_owned()];
    let err_missing_target = discover_ios_env(
        true,
        &only_host,
        Some("Xcode 27.2".to_owned()),
        Some((PathBuf::from("/tmp"), "27.2".to_owned())),
        Some((PathBuf::from("/tmp"), "27.2".to_owned())),
        None,
    )
    .err()
    .ok_or_else(|| "N1b: esperado erro para target iOS ausente".to_owned())?;
    if !err_missing_target.contains(TARGET_DEVICE) {
        return Err(format!("N1b: diagnóstico inesperado: {err_missing_target}"));
    }
    println!("[N1 pré-requisitos ausentes] PASS -> {err_missing_target}");

    // N2: Retirar uma variante do XCFramework (cópia descartável sem ios-arm64-simulator)
    let missing_variant_dir = temp.path.join("missing_variant.xcframework");
    copy_dir_recursive(&xcfw_path, &missing_variant_dir)?;
    let sim_slice = missing_variant_dir.join("ios-arm64-simulator");
    fs::remove_dir_all(&sim_slice)
        .map_err(|e| format!("falha ao remover variante simulador na cópia: {e}"))?;
    let err_n2 = inspect_xcframework(&missing_variant_dir)
        .err()
        .ok_or_else(|| "N2: esperado erro para variante ausente".to_owned())?;
    if !err_n2.contains("ios-arm64-simulator") {
        return Err(format!("N2: diagnóstico inesperado: {err_n2}"));
    }
    println!("[N2 variante ausente] PASS -> {err_n2}");

    // N3: Trocar device por simulator mantendo arquitetura arm64
    let swapped_dir = temp.path.join("swapped_platform.xcframework");
    copy_dir_recursive(&xcfw_path, &swapped_dir)?;
    let sim_lib = swapped_dir.join("ios-arm64-simulator/libvultus_ffi.a");
    let dev_lib = swapped_dir.join("ios-arm64/libvultus_ffi.a");
    fs::copy(&sim_lib, &dev_lib)
        .map_err(|e| format!("falha ao trocar device por simulator na cópia: {e}"))?;
    let err_n3 = inspect_xcframework(&swapped_dir)
        .err()
        .ok_or_else(|| "N3: esperado erro para plataforma Mach-O trocada".to_owned())?;
    if !err_n3.contains("plataforma Mach-O incorreta") || !err_n3.contains("IOSSIMULATOR") {
        return Err(format!("N3: diagnóstico inesperado: {err_n3}"));
    }
    println!("[N3 device trocado por simulator (mesma arch arm64)] PASS -> {err_n3}");

    // N4: Injetar modelo/fixture proibido dentro do XCFramework
    let leaked_dir = temp.path.join("leaked_model.xcframework");
    copy_dir_recursive(&xcfw_path, &leaked_dir)?;
    fs::write(leaked_dir.join("ios-arm64/leak.onnx"), b"dummy")
        .map_err(|e| format!("falha ao gravar arquivo proibido: {e}"))?;
    let err_n4 = inspect_xcframework(&leaked_dir)
        .err()
        .ok_or_else(|| "N4: esperado erro para modelo proibido no XCFramework".to_owned())?;
    if !err_n4.contains("arquivo proibido") {
        return Err(format!("N4: diagnóstico inesperado: {err_n4}"));
    }
    println!("[N4 peso/fixture proibido no XCFramework] PASS -> {err_n4}");

    // Revalidar versão íntegra original
    let intact = inspect_xcframework(&xcfw_path)?;
    print_xcframework_report(&intact);
    println!("\n[Intact XCFramework re-verification] PASS");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_macho64_build_version_for_ios_and_simulator() {
        let mut obj = vec![0_u8; 64];
        obj[0..4].copy_from_slice(&0xFEED_FACF_u32.to_le_bytes());
        obj[4..8].copy_from_slice(&0x0100_000C_u32.to_le_bytes());
        obj[16..20].copy_from_slice(&1_u32.to_le_bytes());
        // LC_BUILD_VERSION (0x32), cmdsize = 24, platform = 7 (IOSSIMULATOR), minos = 16.0
        obj[32..36].copy_from_slice(&0x32_u32.to_le_bytes());
        obj[36..40].copy_from_slice(&24_u32.to_le_bytes());
        obj[40..44].copy_from_slice(&PLATFORM_IOSSIMULATOR.to_le_bytes());
        obj[44..48].copy_from_slice(&(16_u32 << 16).to_le_bytes());

        let (plat, maj, min) = parse_macho64_build_version(&obj)
            .expect("parse macho")
            .expect("expected LC_BUILD_VERSION");
        assert_eq!(plat, PLATFORM_IOSSIMULATOR);
        assert_eq!((maj, min), (16, 0));
    }

    #[test]
    fn discover_ios_env_reports_missing_prerequisites_clearly() {
        let err = discover_ios_env(false, &[], None, None, None, None).unwrap_err();
        assert!(err.contains("macOS"));

        let err_target = discover_ios_env(
            true,
            &["aarch64-apple-darwin".to_owned()],
            Some("Xcode 27.2".to_owned()),
            Some((PathBuf::from("/tmp"), "27.2".to_owned())),
            Some((PathBuf::from("/tmp"), "27.2".to_owned())),
            None,
        )
        .unwrap_err();
        assert!(err_target.contains(TARGET_DEVICE));
    }
}
