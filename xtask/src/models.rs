use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs::{self, File};
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::Path;
use std::process::Command;

use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::fixtures;
use crate::gates::GateCtx;

pub(crate) const MAX_FIXTURE_BYTES: u64 = 300 * 1024;
const MAX_QUOTE_CHARS: usize = 300;
const STREAM_BUF_BYTES: usize = 16 * 1024;

const VALID_TASKS: &[&str] = &[
    "detection",
    "landmarks",
    "quality",
    "recognition",
    "pad",
    "eye_state",
    "head_pose",
    "deepfake",
];
const VALID_FORMATS: &[&str] = &["onnx", "tflite", "ncnn", "pytorch", "other"];
const VALID_MOBILE_FIT: &[&str] = &["good", "possible", "poor", "unknown"];
const VALID_CLASSIFICATIONS: &[&str] = &["green", "yellow", "red", "unknown"];
const VALID_COMMERCIAL_USE: &[&str] = &["yes", "no", "unclear", "unknown"];
const VALID_CONSENT: &[&str] = &["yes", "no", "unknown"];
const VALID_DATASET_USE: &[&str] = &["train", "eval", "none"];
const VALID_ARTIFACT_USAGE: &[&str] = &["distributable", "internal-poc"];
const VALID_FIXTURE_LICENSES: &[&str] = &["public-domain", "CC0-1.0"];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LicensesFile {
    schema_version: u32,
    permissive: Vec<String>,
    restrictive: Vec<String>,
    review: Vec<String>,
}

struct LicenseLists {
    permissive: BTreeSet<String>,
    restrictive: BTreeSet<String>,
    review: BTreeSet<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RegistryFile {
    schema_version: u32,
    model: Vec<ModelEntry>,
    dataset: Vec<DatasetEntry>,
    runtime: Vec<RuntimeEntry>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EvidenceEntry {
    field: String,
    url: String,
    accessed: String,
    quote: String,
    #[serde(default)]
    location: Option<String>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum SizeMb {
    Float(f64),
    Int(i64),
    Text(String),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ModelEntry {
    id: String,
    task: String,
    name: String,
    upstream: String,
    version: String,
    format: Vec<String>,
    size_mb: SizeMb,
    input: String,
    code_license: String,
    weights_license: String,
    training_data: Vec<String>,
    reported_quality: String,
    mobile_fit: String,
    classification: String,
    rationale: String,
    legal_questions: Vec<String>,
    evidence: Vec<EvidenceEntry>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DatasetEntry {
    id: String,
    name: String,
    url: String,
    license: String,
    commercial_use: String,
    consent_documented: String,
    withdrawn: bool,
    use_in_project: Vec<String>,
    notes: String,
    evidence: Vec<EvidenceEntry>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RuntimeEntry {
    id: String,
    name: String,
    license: String,
    platforms: Vec<String>,
    accelerators: Vec<String>,
    notes: String,
    evidence: Vec<EvidenceEntry>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ManifestFile {
    schema_version: u32,
    artifact: Vec<ArtifactEntry>,
    #[serde(default)]
    runtime_artifact: Vec<RuntimeArtifactEntry>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ArtifactEntry {
    id: String,
    model: String,
    usage: String,
    format: String,
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    derived_from: Option<String>,
    #[serde(default)]
    converter: Option<String>,
    #[serde(default)]
    output_filename: Option<String>,
    sha256: String,
    size_bytes: u64,
    #[serde(default)]
    notes: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RuntimeArtifactEntry {
    id: String,
    runtime: String,
    platform: String,
    url: String,
    sha256: String,
    size_bytes: u64,
    dylib_relpath: String,
    #[serde(default)]
    notes: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ProvenanceFile {
    pub(crate) schema_version: u32,
    pub(crate) fixture: Vec<FixtureEntry>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct FixtureEntry {
    pub(crate) file: String,
    pub(crate) identity: String,
    pub(crate) usage: String,
    pub(crate) session: String,
    pub(crate) year: u16,
    pub(crate) source_url: String,
    pub(crate) license: String,
    pub(crate) license_evidence_url: String,
    pub(crate) author: String,
    pub(crate) sha256: String,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) accessed: String,
}

/// Validates `models/licenses.toml`, `models/registry.toml`, `models/manifest.toml`,
/// and `bench/fixtures/faces/PROVENANCE.toml` without network access.
pub fn gate_models(ctx: &GateCtx) -> Result<(), String> {
    let mut violations = Vec::new();

    let licenses = load_and_validate_licenses(&ctx.repo_root, &mut violations)?;
    let registry = load_and_validate_registry(&ctx.repo_root, &licenses, &mut violations)?;
    load_and_validate_manifest(&ctx.repo_root, &registry, &licenses, &mut violations)?;
    validate_fixtures(&ctx.repo_root, &mut violations)?;

    if violations.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "violações no gate `models`:\n  - {}",
            violations.join("\n  - ")
        ))
    }
}

/// Resolved cached artifact path and expected SHA-256 digest from `models/manifest.toml`.
pub struct ResolvedArtifact {
    pub path: std::path::PathBuf,
    pub sha256_hex: String,
    pub size_bytes: u64,
}

fn models_cache_root(repo_root: &Path) -> std::path::PathBuf {
    std::env::var_os("VULTUS_MODELS_CACHE_DIR")
        .filter(|v| !v.is_empty())
        .map_or_else(
            || repo_root.join("models").join("cache"),
            std::path::PathBuf::from,
        )
}

/// Resolves a model artifact path and expected SHA-256 digest from `models/manifest.toml`.
pub fn resolve_model_artifact(
    repo_root: &Path,
    artifact_id: &str,
) -> Result<ResolvedArtifact, String> {
    let manifest: ManifestFile = parse_toml(
        &repo_root.join("models/manifest.toml"),
        "models/manifest.toml",
    )?;
    let art = manifest
        .artifact
        .iter()
        .find(|a| a.id == artifact_id)
        .ok_or_else(|| {
            format!("artefato `{artifact_id}` não encontrado em models/manifest.toml")
        })?;
    let filename = artifact_filename(art)?;
    let path = models_cache_root(repo_root).join(&art.id).join(filename);
    Ok(ResolvedArtifact {
        path,
        sha256_hex: art.sha256.clone(),
        size_bytes: art.size_bytes,
    })
}

/// Resolves a runtime dylib path and verifies its tarball was unpacked from `models/manifest.toml`.
pub fn resolve_runtime_dylib(
    repo_root: &Path,
    runtime_artifact_id: &str,
) -> Result<std::path::PathBuf, String> {
    let manifest: ManifestFile = parse_toml(
        &repo_root.join("models/manifest.toml"),
        "models/manifest.toml",
    )?;
    let rt = manifest
        .runtime_artifact
        .iter()
        .find(|r| r.id == runtime_artifact_id)
        .ok_or_else(|| {
            format!(
                "runtime_artifact `{runtime_artifact_id}` não encontrado em models/manifest.toml"
            )
        })?;
    let dylib_path = models_cache_root(repo_root)
        .join("runtimes")
        .join(&rt.id)
        .join("unpacked")
        .join(&rt.dylib_relpath);
    if !dylib_path.is_file() {
        return Err(format!(
            "biblioteca dinâmica do runtime `{runtime_artifact_id}` ausente em {}; rode `cargo xtask fetch-models`",
            dylib_path.display()
        ));
    }
    Ok(dylib_path)
}

/// Downloads and verifies (or only verifies with `--verify`) model and runtime artifacts from `models/manifest.toml`.
pub fn run_fetch_models(
    ctx: &GateCtx,
    only: Option<&str>,
    verify_only: bool,
) -> Result<(), String> {
    let mut violations = Vec::new();
    let licenses = load_and_validate_licenses(&ctx.repo_root, &mut violations)?;
    let registry = load_and_validate_registry(&ctx.repo_root, &licenses, &mut violations)?;
    let manifest =
        load_and_validate_manifest(&ctx.repo_root, &registry, &licenses, &mut violations)?;

    if !violations.is_empty() {
        return Err(format!(
            "manifesto/registro inválido antes do fetch:\n  - {}",
            violations.join("\n  - ")
        ));
    }

    let selected_models: Vec<&ArtifactEntry> = match only {
        Some(target_id) => manifest
            .artifact
            .iter()
            .filter(|a| a.id == target_id)
            .collect(),
        None => manifest.artifact.iter().collect(),
    };
    let selected_runtimes: Vec<&RuntimeArtifactEntry> = match only {
        Some(target_id) => manifest
            .runtime_artifact
            .iter()
            .filter(|r| r.id == target_id)
            .collect(),
        None => manifest.runtime_artifact.iter().collect(),
    };

    if let Some(target_id) = only
        && selected_models.is_empty()
        && selected_runtimes.is_empty()
    {
        return Err(format!(
            "artefato `{target_id}` não encontrado em models/manifest.toml"
        ));
    }

    for artifact in selected_models {
        process_artifact(&ctx.repo_root, artifact, verify_only)?;
    }
    for rt in selected_runtimes {
        process_runtime_artifact(&ctx.repo_root, rt, verify_only)?;
    }

    Ok(())
}

/// Converts derived model artifacts declared in `models/manifest.toml` deterministically via `uv`.
pub fn run_convert_models(ctx: &GateCtx) -> Result<(), String> {
    let mut violations = Vec::new();
    let licenses = load_and_validate_licenses(&ctx.repo_root, &mut violations)?;
    let registry = load_and_validate_registry(&ctx.repo_root, &licenses, &mut violations)?;
    let manifest =
        load_and_validate_manifest(&ctx.repo_root, &registry, &licenses, &mut violations)?;

    if !violations.is_empty() {
        return Err(format!(
            "manifesto/registro inválido antes de `convert-models`:\n  - {}",
            violations.join("\n  - ")
        ));
    }

    let derived: Vec<&ArtifactEntry> = manifest
        .artifact
        .iter()
        .filter(|a| a.derived_from.is_some())
        .collect();

    if derived.is_empty() {
        println!("Nenhum artefato derivado declarado em models/manifest.toml.");
        return Ok(());
    }

    for art in derived {
        let src_id = art
            .derived_from
            .as_deref()
            .ok_or_else(|| format!("artefato `{}` sem `derived_from`", art.id))?;
        let src_art = manifest
            .artifact
            .iter()
            .find(|a| a.id == src_id)
            .ok_or_else(|| format!("artefato fonte `{src_id}` não encontrado"))?;

        let src_filename = artifact_filename(src_art)?;
        let src_path = ctx
            .repo_root
            .join("models")
            .join("cache")
            .join(&src_art.id)
            .join(src_filename);
        if !src_path.is_file() {
            return Err(format!(
                "artefato fonte `{src_id}` ausente em {}; rode `cargo xtask fetch-models` primeiro",
                src_path.display()
            ));
        }
        verify_cached_file(src_id, &src_path, src_art.size_bytes, &src_art.sha256)?;

        let out_filename = artifact_filename(art)?;
        let cache_dir = ctx.repo_root.join("models").join("cache").join(&art.id);
        let final_path = cache_dir.join(out_filename);

        if final_path.is_file()
            && verify_cached_file(&art.id, &final_path, art.size_bytes, &art.sha256).is_ok()
        {
            println!(
                "ok (derivado íntegro em cache): {} -> {}",
                art.id,
                final_path.display()
            );
            continue;
        }

        convert_tflite_to_onnx(art, &src_path, &cache_dir, &final_path)?;
    }

    Ok(())
}

fn convert_tflite_to_onnx(
    art: &ArtifactEntry,
    src_path: &Path,
    cache_dir: &Path,
    final_path: &Path,
) -> Result<(), String> {
    if art.format != "onnx" {
        return Err(format!(
            "conversão não suportada para formato `{}` em `{}`",
            art.format, art.id
        ));
    }

    fs::create_dir_all(cache_dir)
        .map_err(|e| format!("falha ao criar diretório {}: {e}", cache_dir.display()))?;

    let tmp_raw = cache_dir.join("raw_convert.onnx.tmp");
    let tmp_canon = cache_dir.join("canon_convert.onnx.tmp");
    let _ = fs::remove_file(&tmp_raw);
    let _ = fs::remove_file(&tmp_canon);

    let py_script = r#"
import sys, onnx, tflite2onnx
src, raw_out, canon_out = sys.argv[1], sys.argv[2], sys.argv[3]
tflite2onnx.convert(src, raw_out)
model = onnx.load(raw_out)
inits = sorted(model.graph.initializer, key=lambda x: x.name)
del model.graph.initializer[:]
model.graph.initializer.extend(inits)
vis = sorted(model.graph.value_info, key=lambda x: x.name)
del model.graph.value_info[:]
model.graph.value_info.extend(vis)
onnx.checker.check_model(model)
with open(canon_out, "wb") as f:
    f.write(model.SerializeToString())
"#;

    let src_str = src_path.to_string_lossy().into_owned();
    let raw_str = tmp_raw.to_string_lossy().into_owned();
    let canon_str = tmp_canon.to_string_lossy().into_owned();

    println!(
        "$ PYTHONHASHSEED=0 uv run --with tflite2onnx==0.4.1 --with onnx==1.23.2 -- python3 -c <canon> {} -> {}",
        src_path.display(),
        final_path.display()
    );
    let output = Command::new("uv")
        .env("PYTHONHASHSEED", "0")
        .args([
            "run",
            "--with",
            "tflite2onnx==0.4.1",
            "--with",
            "onnx==1.23.2",
            "--",
            "python3",
            "-c",
            py_script,
            &src_str,
            &raw_str,
            &canon_str,
        ])
        .output()
        .map_err(|e| format!("falha ao iniciar `uv` para converter `{}`: {e}", art.id))?;

    let _ = fs::remove_file(&tmp_raw);

    if !output.status.success() {
        let _ = fs::remove_file(&tmp_canon);
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "conversão de `{}` falhou ({}): {}",
            art.id,
            output.status,
            stderr.trim()
        ));
    }

    if let Err(err) = verify_cached_file(&art.id, &tmp_canon, art.size_bytes, &art.sha256) {
        let _ = fs::remove_file(&tmp_canon);
        return Err(format!(
            "artefato derivado `{}` divergiu do manifesto (conversão não determinística): {err}",
            art.id
        ));
    }

    fs::rename(&tmp_canon, final_path).map_err(|e| {
        let _ = fs::remove_file(&tmp_canon);
        format!(
            "falha ao mover artefato derivado `{}` para {}: {e}",
            art.id,
            final_path.display()
        )
    })?;

    println!(
        "ok (convertido e verificado): {} ({} bytes, sha256={}) -> {}",
        art.id,
        art.size_bytes,
        art.sha256,
        final_path.display()
    );
    Ok(())
}

fn artifact_filename(artifact: &ArtifactEntry) -> Result<&str, String> {
    if let Some(url) = &artifact.url {
        return filename_from_url(url).ok_or_else(|| {
            format!(
                "models/manifest.toml: artefato `{}`: não foi possível extrair nome de arquivo da URL `{url}`",
                artifact.id
            )
        });
    }
    artifact.output_filename.as_deref().ok_or_else(|| {
        format!(
            "models/manifest.toml: artefato derivado `{}` sem `output_filename`",
            artifact.id
        )
    })
}

fn process_artifact(
    repo_root: &Path,
    artifact: &ArtifactEntry,
    verify_only: bool,
) -> Result<(), String> {
    let filename = artifact_filename(artifact)?;
    let cache_dir = repo_root.join("models").join("cache").join(&artifact.id);
    let final_path = cache_dir.join(filename);

    if artifact.usage == "internal-poc" {
        println!(
            "AVISO: `{}` ({}) — uso restrito a PoC interno (ADR-0010).",
            artifact.id, artifact.model
        );
    }

    if verify_only {
        return verify_existing_artifact(
            &artifact.id,
            artifact.size_bytes,
            &artifact.sha256,
            &final_path,
        );
    }

    if final_path.is_file() {
        if verify_cached_file(
            &artifact.id,
            &final_path,
            artifact.size_bytes,
            &artifact.sha256,
        )
        .is_ok()
        {
            println!(
                "ok (cache íntegro, sem download): {} -> {}",
                artifact.id,
                final_path.display()
            );
            return Ok(());
        }
        println!(
            "aviso: cache existente de `{}` divergente; regenerando/baixando novamente.",
            artifact.id
        );
        let _ = fs::remove_file(&final_path);
    }

    let Some(url) = &artifact.url else {
        println!(
            "aviso: `{}` é derivado de `{}` — rode `cargo xtask convert-models` para gerar.",
            artifact.id,
            artifact.derived_from.as_deref().unwrap_or("?")
        );
        return Ok(());
    };

    download_and_verify_file(
        &artifact.id,
        url,
        artifact.size_bytes,
        &artifact.sha256,
        &cache_dir,
        &final_path,
        filename,
    )
}

fn process_runtime_artifact(
    repo_root: &Path,
    rt: &RuntimeArtifactEntry,
    verify_only: bool,
) -> Result<(), String> {
    let filename = filename_from_url(&rt.url).ok_or_else(|| {
        format!(
            "models/manifest.toml: runtime_artifact `{}`: não foi possível extrair arquivo de `{}`",
            rt.id, rt.url
        )
    })?;
    let cache_dir = repo_root
        .join("models")
        .join("cache")
        .join("runtimes")
        .join(&rt.id);
    let archive_path = cache_dir.join(filename);
    let unpacked_dir = cache_dir.join("unpacked");
    let dylib_path = unpacked_dir.join(&rt.dylib_relpath);

    if verify_only {
        verify_existing_artifact(&rt.id, rt.size_bytes, &rt.sha256, &archive_path)?;
        if !dylib_path.is_file() {
            return Err(format!(
                "runtime_artifact `{}`: dylib ausente em {}",
                rt.id,
                dylib_path.display()
            ));
        }
        return Ok(());
    }

    let archive_ok = archive_path.is_file()
        && verify_cached_file(&rt.id, &archive_path, rt.size_bytes, &rt.sha256).is_ok();
    if archive_ok {
        println!(
            "ok (cache íntegro, sem download): {} -> {}",
            rt.id,
            archive_path.display()
        );
    } else {
        if archive_path.exists() {
            let _ = fs::remove_file(&archive_path);
        }
        download_and_verify_file(
            &rt.id,
            &rt.url,
            rt.size_bytes,
            &rt.sha256,
            &cache_dir,
            &archive_path,
            filename,
        )?;
        if unpacked_dir.exists() {
            let _ = fs::remove_dir_all(&unpacked_dir);
        }
    }

    if !dylib_path.is_file() {
        fs::create_dir_all(&unpacked_dir)
            .map_err(|e| format!("falha ao criar {}: {e}", unpacked_dir.display()))?;
        let archive_str = archive_path.to_string_lossy().into_owned();
        let unpacked_str = unpacked_dir.to_string_lossy().into_owned();
        println!(
            "$ tar -xzf {} -C {}",
            archive_path.display(),
            unpacked_dir.display()
        );
        let status = Command::new("tar")
            .args(["-xzf", &archive_str, "-C", &unpacked_str])
            .status()
            .map_err(|e| format!("falha ao extrair `{}`: {e}", rt.id))?;
        if !status.success() {
            return Err(format!("`tar -xzf` de `{}` falhou ({status})", rt.id));
        }
        if !dylib_path.is_file() {
            return Err(format!(
                "runtime_artifact `{}`: `dylib_relpath` ({}) não encontrado após extração",
                rt.id,
                dylib_path.display()
            ));
        }
    }

    Ok(())
}

fn verify_existing_artifact(
    artifact_id: &str,
    expected_size: u64,
    expected_sha256: &str,
    final_path: &Path,
) -> Result<(), String> {
    if !final_path.is_file() {
        return Err(format!(
            "artefato `{artifact_id}` ausente do cache: {}",
            final_path.display()
        ));
    }
    verify_cached_file(artifact_id, final_path, expected_size, expected_sha256)?;
    println!("ok (verificado): {artifact_id} -> {}", final_path.display());
    Ok(())
}

/// Downloads `url` into `tmp_path` with `curl`; removes the partial file on failure.
pub(crate) fn curl_download(artifact_id: &str, url: &str, tmp_path: &Path) -> Result<(), String> {
    let _ = fs::remove_file(tmp_path);

    let tmp_str = tmp_path.to_string_lossy().into_owned();
    println!("$ curl -fSL --retry 3 -o {} {url}", tmp_path.display());
    let status = Command::new("curl")
        .args(["-fSL", "--retry", "3", "--output", &tmp_str, url])
        .status()
        .map_err(|e| format!("falha ao iniciar `curl` para `{artifact_id}`: {e}"))?;

    if !status.success() {
        let _ = fs::remove_file(tmp_path);
        return Err(format!(
            "download de `{artifact_id}` falhou (`curl` saiu com {status})"
        ));
    }
    Ok(())
}

fn download_and_verify_file(
    artifact_id: &str,
    url: &str,
    expected_size: u64,
    expected_sha256: &str,
    cache_dir: &Path,
    final_path: &Path,
    filename: &str,
) -> Result<(), String> {
    fs::create_dir_all(cache_dir)
        .map_err(|e| format!("falha ao criar diretório {}: {e}", cache_dir.display()))?;

    let tmp_path = cache_dir.join(format!("{filename}.tmp"));
    curl_download(artifact_id, url, &tmp_path)?;

    if let Err(err) = verify_cached_file(artifact_id, &tmp_path, expected_size, expected_sha256) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }

    fs::rename(&tmp_path, final_path).map_err(|e| {
        let _ = fs::remove_file(&tmp_path);
        format!(
            "falha ao mover artefato `{artifact_id}` para {}: {e}",
            final_path.display()
        )
    })?;

    println!(
        "ok (baixado e verificado): {artifact_id} ({expected_size} bytes, sha256={expected_sha256}) -> {}",
        final_path.display()
    );
    Ok(())
}

pub(crate) fn verify_cached_file(
    artifact_id: &str,
    path: &Path,
    expected_size: u64,
    expected_sha256: &str,
) -> Result<(), String> {
    let (actual_size, actual_sha256) = stream_sha256(path, None)?;
    if actual_size != expected_size {
        return Err(format!(
            "artefato `{artifact_id}`: tamanho divergente em {} (esperado {expected_size} B, obtido {actual_size} B)",
            path.display()
        ));
    }
    if actual_sha256 != expected_sha256 {
        return Err(format!(
            "artefato `{artifact_id}`: SHA-256 divergente em {} (esperado {expected_sha256}, obtido {actual_sha256})",
            path.display()
        ));
    }
    Ok(())
}

pub(crate) fn parse_toml<T: for<'de> Deserialize<'de>>(
    path: &Path,
    rel: &str,
) -> Result<T, String> {
    let raw = fs::read_to_string(path).map_err(|e| format!("falha ao ler {rel}: {e}"))?;
    toml::from_str(&raw).map_err(|e| format!("{rel} inválido: {e}"))
}

fn load_and_validate_licenses(
    repo_root: &Path,
    violations: &mut Vec<String>,
) -> Result<LicenseLists, String> {
    let rel = "models/licenses.toml";
    let parsed: LicensesFile = parse_toml(&repo_root.join(rel), rel)?;
    if parsed.schema_version != 1 {
        violations.push(format!(
            "{rel}: `schema_version` esperado 1, obtido {}",
            parsed.schema_version
        ));
    }

    let mut all_seen = BTreeSet::new();
    let permissive = collect_license_list(
        rel,
        "permissive",
        &parsed.permissive,
        &mut all_seen,
        violations,
    );
    let restrictive = collect_license_list(
        rel,
        "restrictive",
        &parsed.restrictive,
        &mut all_seen,
        violations,
    );
    let review = collect_license_list(rel, "review", &parsed.review, &mut all_seen, violations);

    Ok(LicenseLists {
        permissive,
        restrictive,
        review,
    })
}

fn collect_license_list(
    rel: &str,
    list_name: &str,
    items: &[String],
    all_seen: &mut BTreeSet<String>,
    violations: &mut Vec<String>,
) -> BTreeSet<String> {
    let mut set = BTreeSet::new();
    if items.is_empty() {
        violations.push(format!("{rel}: lista `{list_name}` não pode ser vazia"));
        return set;
    }
    for item in items {
        let trimmed = item.trim();
        if trimmed.is_empty() || trimmed != item {
            violations.push(format!(
                "{rel}: lista `{list_name}` contém identificador vazio ou com espaços: `{item}`"
            ));
            continue;
        }
        if !set.insert(item.clone()) {
            violations.push(format!(
                "{rel}: lista `{list_name}` contém duplicata `{item}`"
            ));
        } else if !all_seen.insert(item.clone()) {
            violations.push(format!(
                "{rel}: licença `{item}` duplicada entre listas (`{list_name}`)"
            ));
        }
    }
    set
}

fn load_and_validate_registry(
    repo_root: &Path,
    licenses: &LicenseLists,
    violations: &mut Vec<String>,
) -> Result<RegistryFile, String> {
    let rel = "models/registry.toml";
    let reg: RegistryFile = parse_toml(&repo_root.join(rel), rel)?;
    if reg.schema_version != 1 {
        violations.push(format!(
            "{rel}: `schema_version` esperado 1, obtido {}",
            reg.schema_version
        ));
    }

    let datasets_by_id = validate_datasets(rel, &reg.dataset, violations);
    validate_models(rel, &reg.model, &datasets_by_id, licenses, violations);
    validate_runtimes(rel, &reg.runtime, violations);

    Ok(reg)
}

fn validate_datasets<'a>(
    rel: &str,
    datasets: &'a [DatasetEntry],
    violations: &mut Vec<String>,
) -> BTreeMap<&'a str, &'a DatasetEntry> {
    let mut by_id = BTreeMap::new();
    for ds in datasets {
        if !is_valid_id(&ds.id) {
            violations.push(format!(
                "{rel}: dataset `{}` possui `id` fora de ^[a-z0-9-]+$",
                ds.id
            ));
        }
        if by_id.insert(ds.id.as_str(), ds).is_some() {
            violations.push(format!("{rel}: dataset com `id` duplicado `{}`", ds.id));
        }
        check_non_empty(
            rel,
            &format!("dataset `{}`", ds.id),
            "name",
            &ds.name,
            violations,
        );
        check_non_empty(
            rel,
            &format!("dataset `{}`", ds.id),
            "license",
            &ds.license,
            violations,
        );
        check_non_empty(
            rel,
            &format!("dataset `{}`", ds.id),
            "notes",
            &ds.notes,
            violations,
        );
        check_http_url(
            rel,
            &format!("dataset `{}`", ds.id),
            "url",
            &ds.url,
            false,
            violations,
        );
        check_enum(
            rel,
            &format!("dataset `{}`", ds.id),
            "commercial_use",
            &ds.commercial_use,
            VALID_COMMERCIAL_USE,
            violations,
        );
        check_enum(
            rel,
            &format!("dataset `{}`", ds.id),
            "consent_documented",
            &ds.consent_documented,
            VALID_CONSENT,
            violations,
        );

        if ds.use_in_project.is_empty() {
            violations.push(format!(
                "{rel}: dataset `{}`: `use_in_project` não pode ser vazio",
                ds.id
            ));
        } else {
            for u in &ds.use_in_project {
                check_enum(
                    rel,
                    &format!("dataset `{}`", ds.id),
                    "use_in_project",
                    u,
                    VALID_DATASET_USE,
                    violations,
                );
            }
            if ds.use_in_project.iter().any(|u| u == "none") && ds.use_in_project.len() > 1 {
                violations.push(format!(
                    "{rel}: dataset `{}`: `use_in_project` com `none` não pode combinar com `train`/`eval`",
                    ds.id
                ));
            }
        }

        validate_evidence_list(
            rel,
            &format!("dataset `{}`", ds.id),
            &ds.evidence,
            violations,
        );
        if !ds.evidence.iter().any(|e| e.field == "license") {
            violations.push(format!(
                "{rel}: dataset `{}`: falta evidência mínima obrigatória para `field = \"license\"`",
                ds.id
            ));
        }
    }
    by_id
}

fn validate_models(
    rel: &str,
    models: &[ModelEntry],
    datasets_by_id: &BTreeMap<&str, &DatasetEntry>,
    licenses: &LicenseLists,
    violations: &mut Vec<String>,
) {
    let mut seen_ids = BTreeSet::new();
    let mut green_datasets = BTreeSet::new();

    for m in models {
        validate_single_model(
            rel,
            m,
            datasets_by_id,
            licenses,
            &mut seen_ids,
            &mut green_datasets,
            violations,
        );
    }

    for ds_id in green_datasets {
        if let Some(ds) = datasets_by_id.get(ds_id) {
            if !ds.evidence.iter().any(|e| e.field == "commercial_use") {
                violations.push(format!(
                    "{rel}: dataset `{ds_id}` (referenciado por modelo `green`) exige evidência para `field = \"commercial_use\"`"
                ));
            }
            if !ds.evidence.iter().any(|e| e.field == "consent_documented") {
                violations.push(format!(
                    "{rel}: dataset `{ds_id}` (referenciado por modelo `green`) exige evidência para `field = \"consent_documented\"`"
                ));
            }
        }
    }
}

fn validate_single_model<'a>(
    rel: &str,
    m: &'a ModelEntry,
    datasets_by_id: &BTreeMap<&str, &DatasetEntry>,
    licenses: &LicenseLists,
    seen_ids: &mut BTreeSet<&'a str>,
    green_datasets: &mut BTreeSet<&'a str>,
    violations: &mut Vec<String>,
) {
    let scope = format!("modelo `{}`", m.id);
    if !is_valid_id(&m.id) {
        violations.push(format!("{rel}: {scope} possui `id` fora de ^[a-z0-9-]+$"));
    }
    if !seen_ids.insert(m.id.as_str()) {
        violations.push(format!("{rel}: `id` duplicado `{}` em [[model]]", m.id));
    }
    check_enum(rel, &scope, "task", &m.task, VALID_TASKS, violations);
    check_non_empty(rel, &scope, "name", &m.name, violations);
    check_http_url(rel, &scope, "upstream", &m.upstream, false, violations);
    check_non_empty(rel, &scope, "version", &m.version, violations);
    check_non_empty(rel, &scope, "input", &m.input, violations);
    check_non_empty(
        rel,
        &scope,
        "reported_quality",
        &m.reported_quality,
        violations,
    );
    check_non_empty(rel, &scope, "rationale", &m.rationale, violations);
    check_enum(
        rel,
        &scope,
        "mobile_fit",
        &m.mobile_fit,
        VALID_MOBILE_FIT,
        violations,
    );
    check_enum(
        rel,
        &scope,
        "classification",
        &m.classification,
        VALID_CLASSIFICATIONS,
        violations,
    );

    if m.format.is_empty() {
        violations.push(format!("{rel}: {scope}: `format` não pode ser vazio"));
    } else {
        for f in &m.format {
            check_enum(rel, &scope, "format", f, VALID_FORMATS, violations);
        }
    }

    validate_size_mb(rel, &scope, &m.size_mb, violations);
    check_known_license_or_unknown(
        rel,
        &scope,
        "code_license",
        &m.code_license,
        licenses,
        violations,
    );
    check_known_license_or_unknown(
        rel,
        &scope,
        "weights_license",
        &m.weights_license,
        licenses,
        violations,
    );

    validate_model_evidence_and_class(
        rel,
        &scope,
        m,
        datasets_by_id,
        licenses,
        green_datasets,
        violations,
    );
}

fn validate_model_evidence_and_class<'a>(
    rel: &str,
    scope: &str,
    m: &'a ModelEntry,
    datasets_by_id: &BTreeMap<&str, &DatasetEntry>,
    licenses: &LicenseLists,
    green_datasets: &mut BTreeSet<&'a str>,
    violations: &mut Vec<String>,
) {
    let mut refs_ok = true;
    for ds_id in &m.training_data {
        if !datasets_by_id.contains_key(ds_id.as_str()) {
            violations.push(format!(
                "{rel}: {scope}: `training_data` aponta para dataset inexistente `{ds_id}`"
            ));
            refs_ok = false;
        }
    }

    validate_evidence_list(rel, scope, &m.evidence, violations);
    if !m.evidence.iter().any(|e| e.field == "code_license") {
        violations.push(format!(
            "{rel}: {scope}: falta evidência mínima para `field = \"code_license\"`"
        ));
    }
    if !m.evidence.iter().any(|e| e.field == "weights_license") {
        violations.push(format!(
            "{rel}: {scope}: falta evidência mínima para `field = \"weights_license\"`"
        ));
    }

    if refs_ok {
        let derived = derive_classification(m, datasets_by_id, licenses);
        if m.classification != derived {
            violations.push(format!(
                "{rel}: {scope}: `classification` divergente pela regra §3 (declarado `{}`, derivado `{derived}`)",
                m.classification
            ));
        }
        if derived == "green" {
            if !m.evidence.iter().any(|e| e.field == "training_data") {
                violations.push(format!(
                    "{rel}: {scope}: modelo `green` exige evidência para `field = \"training_data\"`"
                ));
            }
            for ds_id in &m.training_data {
                green_datasets.insert(ds_id.as_str());
            }
        }
    }

    let needs_legal_q = m.classification == "unknown"
        || m.classification == "yellow"
        || licenses.review.contains(&m.code_license)
        || licenses.review.contains(&m.weights_license);
    if needs_legal_q && m.legal_questions.is_empty() {
        violations.push(format!(
            "{rel}: {scope}: `legal_questions` obrigatório e não vazio para classe `{}` / licença em REVIEW",
            m.classification
        ));
    }
}

fn validate_runtimes(rel: &str, runtimes: &[RuntimeEntry], violations: &mut Vec<String>) {
    let mut seen_ids = BTreeSet::new();
    for rt in runtimes {
        let scope = format!("runtime `{}`", rt.id);
        if !is_valid_id(&rt.id) {
            violations.push(format!("{rel}: {scope} possui `id` fora de ^[a-z0-9-]+$"));
        }
        if !seen_ids.insert(rt.id.as_str()) {
            violations.push(format!("{rel}: `id` duplicado `{}` em [[runtime]]", rt.id));
        }
        check_non_empty(rel, &scope, "name", &rt.name, violations);
        check_non_empty(rel, &scope, "license", &rt.license, violations);
        check_non_empty(rel, &scope, "notes", &rt.notes, violations);
        if rt.platforms.is_empty() {
            violations.push(format!("{rel}: {scope}: `platforms` não pode ser vazio"));
        }
        if rt.accelerators.is_empty() {
            violations.push(format!("{rel}: {scope}: `accelerators` não pode ser vazio"));
        }
        validate_evidence_list(rel, &scope, &rt.evidence, violations);
        if !rt.evidence.iter().any(|e| e.field == "license") {
            violations.push(format!(
                "{rel}: {scope}: falta evidência mínima para `field = \"license\"`"
            ));
        }
    }
}

fn validate_evidence_list(
    rel: &str,
    scope: &str,
    evidences: &[EvidenceEntry],
    violations: &mut Vec<String>,
) {
    for (idx, ev) in evidences.iter().enumerate() {
        let ev_scope = format!("{scope} evidência #{} (`{}`)", idx + 1, ev.field);
        check_non_empty(rel, &ev_scope, "field", &ev.field, violations);
        check_http_url(rel, &ev_scope, "url", &ev.url, false, violations);
        if !is_valid_iso_date(&ev.accessed) {
            violations.push(format!(
                "{rel}: {ev_scope}: `accessed` inválido `{}` (esperado AAAA-MM-DD)",
                ev.accessed
            ));
        }
        if ev.quote.trim().is_empty() {
            violations.push(format!("{rel}: {ev_scope}: `quote` não pode ser vazio"));
        } else if ev.quote.chars().count() > MAX_QUOTE_CHARS {
            violations.push(format!(
                "{rel}: {ev_scope}: `quote` excede {MAX_QUOTE_CHARS} caracteres ({})",
                ev.quote.chars().count()
            ));
        }
        if let Some(loc) = &ev.location
            && loc.trim().is_empty()
        {
            violations.push(format!(
                "{rel}: {ev_scope}: `location` informado não pode ser vazio"
            ));
        }
    }
}

fn derive_classification(
    model: &ModelEntry,
    datasets_by_id: &BTreeMap<&str, &DatasetEntry>,
    licenses: &LicenseLists,
) -> &'static str {
    let code = model.code_license.as_str();
    let weights = model.weights_license.as_str();

    if licenses.restrictive.contains(code) || licenses.restrictive.contains(weights) {
        return "red";
    }

    if code == "unknown"
        || weights == "unknown"
        || licenses.review.contains(code)
        || licenses.review.contains(weights)
        || !licenses.permissive.contains(code)
        || !licenses.permissive.contains(weights)
    {
        return "unknown";
    }

    if model.training_data.is_empty() {
        return "yellow";
    }

    for ds_id in &model.training_data {
        let Some(ds) = datasets_by_id.get(ds_id.as_str()) else {
            return "yellow";
        };
        if ds.withdrawn
            || matches!(ds.commercial_use.as_str(), "no" | "unclear" | "unknown")
            || matches!(ds.consent_documented.as_str(), "no" | "unknown")
        {
            return "yellow";
        }
    }

    "green"
}

#[allow(clippy::too_many_lines)]
fn load_and_validate_manifest(
    repo_root: &Path,
    registry: &RegistryFile,
    licenses: &LicenseLists,
    violations: &mut Vec<String>,
) -> Result<ManifestFile, String> {
    let rel = "models/manifest.toml";
    let manifest: ManifestFile = parse_toml(&repo_root.join(rel), rel)?;
    if manifest.schema_version != 1 {
        violations.push(format!(
            "{rel}: `schema_version` esperado 1, obtido {}",
            manifest.schema_version
        ));
    }
    if manifest.artifact.is_empty() {
        violations.push(format!("{rel}: lista [[artifact]] não pode ser vazia"));
    }

    let models_by_id: BTreeMap<&str, &ModelEntry> =
        registry.model.iter().map(|m| (m.id.as_str(), m)).collect();
    let runtimes_by_id: BTreeMap<&str, &RuntimeEntry> = registry
        .runtime
        .iter()
        .map(|r| (r.id.as_str(), r))
        .collect();
    let artifacts_by_id: BTreeMap<&str, &ArtifactEntry> = manifest
        .artifact
        .iter()
        .map(|a| (a.id.as_str(), a))
        .collect();
    let mut seen_ids = BTreeSet::new();

    for art in &manifest.artifact {
        let scope = format!("artefato `{}`", art.id);
        if !is_valid_id(&art.id) {
            violations.push(format!("{rel}: {scope} possui `id` fora de ^[a-z0-9-]+$"));
        }
        if !seen_ids.insert(art.id.as_str()) {
            violations.push(format!(
                "{rel}: `id` duplicado `{}` em [[artifact]]",
                art.id
            ));
        }
        check_enum(
            rel,
            &scope,
            "usage",
            &art.usage,
            VALID_ARTIFACT_USAGE,
            violations,
        );
        check_enum(
            rel,
            &scope,
            "format",
            &art.format,
            VALID_FORMATS,
            violations,
        );
        match (&art.url, &art.derived_from) {
            (Some(url), None) => {
                check_http_url(rel, &scope, "url", url, true, violations);
                if filename_from_url(url).is_none() {
                    violations.push(format!(
                        "{rel}: {scope}: `url` sem nome de arquivo válido (`{url}`)"
                    ));
                }
                if art.converter.is_some() || art.output_filename.is_some() {
                    violations.push(format!(
                        "{rel}: {scope}: `converter`/`output_filename` só são válidos com `derived_from`"
                    ));
                }
            }
            (None, Some(src_id)) => {
                if let Some(conv) = &art.converter {
                    check_non_empty(rel, &scope, "converter", conv, violations);
                } else {
                    violations.push(format!(
                        "{rel}: {scope}: artefato derivado exige `converter`"
                    ));
                }
                if let Some(out_name) = &art.output_filename {
                    if out_name.is_empty()
                        || out_name.contains('/')
                        || out_name.contains('\\')
                        || out_name.contains("..")
                    {
                        violations.push(format!(
                            "{rel}: {scope}: `output_filename` inválido (`{out_name}`)"
                        ));
                    }
                } else {
                    violations.push(format!(
                        "{rel}: {scope}: artefato derivado exige `output_filename`"
                    ));
                }
                if let Some(src_art) = artifacts_by_id.get(src_id.as_str()) {
                    if src_art.derived_from.is_some() {
                        violations.push(format!(
                            "{rel}: {scope}: `derived_from` (`{src_id}`) não pode apontar para outro derivado"
                        ));
                    }
                    if src_art.model != art.model || src_art.usage != art.usage {
                        violations.push(format!(
                            "{rel}: {scope}: `model` e `usage` devem coincidir com `{src_id}`"
                        ));
                    }
                } else {
                    violations.push(format!(
                        "{rel}: {scope}: `derived_from` aponta para artefato inexistente `{src_id}`"
                    ));
                }
            }
            (Some(_), Some(_)) => {
                violations.push(format!(
                    "{rel}: {scope}: informe `url` ou `derived_from`, nunca ambos"
                ));
            }
            (None, None) => {
                violations.push(format!(
                    "{rel}: {scope}: obrigatório informar `url` ou `derived_from`"
                ));
            }
        }
        if !is_valid_sha256_hex(&art.sha256) {
            violations.push(format!(
                "{rel}: {scope}: `sha256` deve ter 64 dígitos hexadecimais minúsculos"
            ));
        }
        if art.size_bytes == 0 {
            violations.push(format!("{rel}: {scope}: `size_bytes` deve ser > 0"));
        }
        let _ = &art.notes;

        let Some(model) = models_by_id.get(art.model.as_str()) else {
            violations.push(format!(
                "{rel}: {scope}: `model` aponta para modelo inexistente `{}` em models/registry.toml",
                art.model
            ));
            continue;
        };

        let derived_conversion_ok = art.derived_from.is_some()
            && art.format == "onnx"
            && artifacts_by_id
                .get(art.derived_from.as_deref().unwrap_or(""))
                .is_some_and(|src| {
                    src.format == "tflite" && model.format.iter().any(|f| f == "tflite")
                });

        if !derived_conversion_ok && !model.format.iter().any(|f| f == &art.format) {
            violations.push(format!(
                "{rel}: {scope}: `format = \"{}\"` incompatível com modelo `{}` ({:?})",
                art.format, model.id, model.format
            ));
        }

        match model.classification.as_str() {
            "red" | "unknown" => {
                violations.push(format!(
                    "{rel}: {scope}: modelo `{}` tem classificação `{}` proibida (ADR-0010)",
                    model.id, model.classification
                ));
            }
            "yellow" if art.usage != "internal-poc" => {
                violations.push(format!(
                    "{rel}: {scope}: modelo `yellow` (`{}`) exige `usage = \"internal-poc\"` (ADR-0010)",
                    model.id
                ));
            }
            _ => {}
        }
    }

    for rt_art in &manifest.runtime_artifact {
        let scope = format!("runtime_artifact `{}`", rt_art.id);
        if !is_valid_id(&rt_art.id) {
            violations.push(format!("{rel}: {scope} possui `id` fora de ^[a-z0-9-]+$"));
        }
        if !seen_ids.insert(rt_art.id.as_str()) {
            violations.push(format!(
                "{rel}: `id` duplicado `{}` entre artefatos",
                rt_art.id
            ));
        }
        check_non_empty(rel, &scope, "platform", &rt_art.platform, violations);
        check_http_url(rel, &scope, "url", &rt_art.url, true, violations);
        if filename_from_url(&rt_art.url).is_none() {
            violations.push(format!(
                "{rel}: {scope}: `url` sem nome de arquivo válido (`{}`)",
                rt_art.url
            ));
        }
        if !is_valid_sha256_hex(&rt_art.sha256) {
            violations.push(format!(
                "{rel}: {scope}: `sha256` deve ter 64 dígitos hexadecimais minúsculos"
            ));
        }
        if rt_art.size_bytes == 0 {
            violations.push(format!("{rel}: {scope}: `size_bytes` deve ser > 0"));
        }
        if rt_art.dylib_relpath.trim().is_empty()
            || rt_art.dylib_relpath.starts_with('/')
            || rt_art.dylib_relpath.contains("..")
        {
            violations.push(format!(
                "{rel}: {scope}: `dylib_relpath` inválido (`{}`)",
                rt_art.dylib_relpath
            ));
        }
        let _ = &rt_art.notes;

        let Some(rt_reg) = runtimes_by_id.get(rt_art.runtime.as_str()) else {
            violations.push(format!(
                "{rel}: {scope}: `runtime` aponta para runtime inexistente `{}` em models/registry.toml",
                rt_art.runtime
            ));
            continue;
        };

        let license_ok = rt_reg
            .license
            .split(" OR ")
            .any(|tok| licenses.permissive.contains(tok.trim()));
        if !license_ok {
            violations.push(format!(
                "{rel}: {scope}: licença `{}` do runtime `{}` não está na lista `permissive`",
                rt_reg.license, rt_reg.id
            ));
        }
    }

    Ok(manifest)
}

fn validate_fixtures(repo_root: &Path, violations: &mut Vec<String>) -> Result<(), String> {
    let faces_dir = repo_root.join("bench").join("fixtures").join("faces");
    let rel = "bench/fixtures/faces/PROVENANCE.toml";
    let provenance: ProvenanceFile = parse_toml(&faces_dir.join("PROVENANCE.toml"), rel)?;

    if provenance.schema_version != 1 {
        violations.push(format!(
            "{rel}: `schema_version` esperado 1, obtido {}",
            provenance.schema_version
        ));
    }

    check_tracked_fixture_images(&repo_root_of(&faces_dir), violations)?;

    let mut seen_files = BTreeSet::new();
    let mut seen_hashes: BTreeMap<String, String> = BTreeMap::new();
    let mut identity_sessions: BTreeMap<&str, Vec<&str>> = BTreeMap::new();

    for fix in &provenance.fixture {
        validate_single_fixture(
            rel,
            &faces_dir,
            fix,
            &mut seen_files,
            &mut seen_hashes,
            &mut identity_sessions,
            violations,
        );
    }

    let genuine_pairs = identity_sessions
        .iter()
        .filter(|(id, sessions)| {
            if sessions.len() >= 2 {
                let unique: BTreeSet<&str> = sessions.iter().copied().collect();
                if unique.len() < sessions.len() {
                    violations.push(format!(
                        "{rel}: identidade `{id}` repete `session` em par genuíno (F2 exige sessões distintas)"
                    ));
                }
                true
            } else {
                false
            }
        })
        .count();

    if provenance.fixture.len() < 6 || provenance.fixture.len() > 10 {
        violations.push(format!(
            "{rel}: quantidade de fixtures deve estar entre 6 e 10 (encontrado {})",
            provenance.fixture.len()
        ));
    }
    if genuine_pairs < 3 {
        violations.push(format!(
            "{rel}: exigidas ao menos 3 identidades com >= 2 imagens cada (encontrado {genuine_pairs})"
        ));
    }

    report_missing_fixtures(rel, &faces_dir, &provenance.fixture, violations);
    check_untracked_fixtures(rel, &faces_dir, &seen_files, violations)
}

fn repo_root_of(faces_dir: &Path) -> std::path::PathBuf {
    faces_dir
        .ancestors()
        .nth(3)
        .map_or_else(|| faces_dir.to_path_buf(), Path::to_path_buf)
}

/// As fotos de fixtures não são versionadas: qualquer imagem rastreada pelo Git é violação.
fn check_tracked_fixture_images(
    repo_root: &Path,
    violations: &mut Vec<String>,
) -> Result<(), String> {
    let Some(tracked) = fixtures::tracked_fixture_images(repo_root)? else {
        return Ok(());
    };
    for path in tracked {
        violations.push(format!(
            "{path}: foto de fixture rastreada pelo Git; fotos não são versionadas (remova do índice com `git rm --cached` e rode `cargo xtask fetch-fixtures`)"
        ));
    }
    Ok(())
}

/// Fotos ausentes são aceitas com aviso, exceto com `VULTUS_REQUIRE_FIXTURES=1` (CI).
fn report_missing_fixtures(
    rel: &str,
    faces_dir: &Path,
    fixtures_list: &[FixtureEntry],
    violations: &mut Vec<String>,
) {
    let missing: Vec<&str> = fixtures_list
        .iter()
        .filter(|f| is_safe_fixture_filename(&f.file) && !faces_dir.join(&f.file).is_file())
        .map(|f| f.file.as_str())
        .collect();
    if missing.is_empty() {
        return;
    }
    let list = missing.join(", ");
    if fixtures::require_fixtures() {
        violations.push(format!(
            "{rel}: fotos ausentes ({list}) com {}=1; rode `cargo xtask fetch-fixtures` antes",
            fixtures::REQUIRE_ENV
        ));
    } else {
        println!(
            "aviso: {} foto(s) de fixtures ausente(s) ({list}); rode `cargo xtask fetch-fixtures` (obrigatório com {}=1)",
            missing.len(),
            fixtures::REQUIRE_ENV
        );
    }
}

fn validate_single_fixture<'a>(
    rel: &str,
    faces_dir: &Path,
    fix: &'a FixtureEntry,
    seen_files: &mut BTreeSet<&'a str>,
    seen_hashes: &mut BTreeMap<String, String>,
    identity_sessions: &mut BTreeMap<&'a str, Vec<&'a str>>,
    violations: &mut Vec<String>,
) {
    let scope = format!("fixture `{}`", fix.file);
    if !is_safe_fixture_filename(&fix.file) {
        violations.push(format!(
            "{rel}: {scope}: nome de arquivo inválido (use nome simples .jpg/.jpeg/.png)"
        ));
        return;
    }
    if !seen_files.insert(fix.file.as_str()) {
        violations.push(format!("{rel}: arquivo duplicado `{}`", fix.file));
    }
    check_non_empty(rel, &scope, "identity", &fix.identity, violations);
    if fix.usage != "internal-test" {
        violations.push(format!(
            "{rel}: {scope}: `usage` deve ser \"internal-test\" (F1), obtido `{}`",
            fix.usage
        ));
    }
    check_non_empty(rel, &scope, "session", &fix.session, violations);
    if !(1900..=2100).contains(&fix.year) {
        violations.push(format!(
            "{rel}: {scope}: `year` fora de 1900..=2100 ({})",
            fix.year
        ));
    }
    check_http_url(rel, &scope, "source_url", &fix.source_url, true, violations);
    check_enum(
        rel,
        &scope,
        "license",
        &fix.license,
        VALID_FIXTURE_LICENSES,
        violations,
    );
    check_http_url(
        rel,
        &scope,
        "license_evidence_url",
        &fix.license_evidence_url,
        true,
        violations,
    );
    check_non_empty(rel, &scope, "author", &fix.author, violations);
    if !is_valid_sha256_hex(&fix.sha256) {
        violations.push(format!(
            "{rel}: {scope}: `sha256` inválido (esperado 64 hex minúsculo)"
        ));
    } else if let Some(prev_file) = seen_hashes.insert(fix.sha256.clone(), fix.file.clone()) {
        violations.push(format!(
            "{rel}: {scope}: hash duplicado com `{prev_file}` (F2 proíbe mesma foto em dois arquivos)"
        ));
    }
    if fix.width == 0 || fix.height == 0 {
        violations.push(format!(
            "{rel}: {scope}: dimensões width/height devem ser > 0"
        ));
    }
    if !is_valid_iso_date(&fix.accessed) {
        violations.push(format!(
            "{rel}: {scope}: `accessed` inválido `{}` (esperado AAAA-MM-DD)",
            fix.accessed
        ));
    }

    identity_sessions
        .entry(fix.identity.as_str())
        .or_default()
        .push(fix.session.as_str());

    let file_path = faces_dir.join(&fix.file);
    if !file_path.is_file() {
        // Ausência é tratada em `report_missing_fixtures` (aviso, ou violação com
        // `VULTUS_REQUIRE_FIXTURES=1`); fotos não são versionadas.
        return;
    }

    match stream_sha256(&file_path, Some(MAX_FIXTURE_BYTES)) {
        Ok((size, actual_sha256)) => {
            if size == 0 {
                violations.push(format!("{rel}: {scope}: arquivo vazio"));
            }
            if actual_sha256 != fix.sha256 {
                violations.push(format!(
                    "{rel}: {scope}: SHA-256 divergente (esperado {}, obtido {actual_sha256})",
                    fix.sha256
                ));
            }
        }
        Err(err) => violations.push(format!("{rel}: {scope}: {err}")),
    }

    match read_image_dimensions(&file_path) {
        Ok((w, h)) => {
            if w != fix.width || h != fix.height {
                violations.push(format!(
                    "{rel}: {scope}: dimensões divergentes (declarado {}x{}, real {w}x{h})",
                    fix.width, fix.height
                ));
            }
        }
        Err(err) => violations.push(format!("{rel}: {scope}: {err}")),
    }
}

fn check_untracked_fixtures(
    rel: &str,
    faces_dir: &Path,
    seen_files: &BTreeSet<&str>,
    violations: &mut Vec<String>,
) -> Result<(), String> {
    let entries = fs::read_dir(faces_dir)
        .map_err(|e| format!("falha ao listar {}: {e}", faces_dir.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("falha ao ler entrada de faces/: {e}"))?;
        let name_os = entry.file_name();
        let name = name_os.to_string_lossy();
        if name == "PROVENANCE.toml" || name == ".DS_Store" {
            continue;
        }
        if !seen_files.contains(name.as_ref()) {
            violations.push(format!(
                "{rel}: arquivo `{name}` em bench/fixtures/faces/ não possui entrada no PROVENANCE.toml"
            ));
        }
    }

    Ok(())
}

/// Streams a file through `Sha256` using a fixed stack buffer (without loading it into memory).
pub(crate) fn stream_sha256(path: &Path, max_bytes: Option<u64>) -> Result<(u64, String), String> {
    let mut file =
        File::open(path).map_err(|e| format!("falha ao abrir {}: {e}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = [0_u8; STREAM_BUF_BYTES];
    let mut total: u64 = 0;

    loop {
        let read = file
            .read(&mut buf)
            .map_err(|e| format!("falha ao ler {}: {e}", path.display()))?;
        if read == 0 {
            break;
        }
        total = total.saturating_add(read as u64);
        if let Some(limit) = max_bytes
            && total > limit
        {
            return Err(format!(
                "arquivo excede limite de {limit} bytes (>{total} bytes)"
            ));
        }
        if let Some(slice) = buf.get(..read) {
            hasher.update(slice);
        }
    }

    let digest = hasher.finalize();
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        let _ = write!(hex, "{byte:02x}");
    }
    Ok((total, hex))
}

pub(crate) fn read_image_dimensions(path: &Path) -> Result<(u32, u32), String> {
    let file = File::open(path).map_err(|e| format!("falha ao abrir {}: {e}", path.display()))?;
    let mut reader = BufReader::new(file);
    let mut header = [0_u8; 24];
    let n = reader
        .read(&mut header)
        .map_err(|e| format!("falha ao ler cabeçalho de {}: {e}", path.display()))?;

    if n >= 24 && header.get(..8) == Some(b"\x89PNG\r\n\x1a\n".as_slice()) {
        if header.get(12..16) != Some(b"IHDR".as_slice()) {
            return Err("PNG sem chunk IHDR inicial".to_owned());
        }
        let w = u32::from_be_bytes([
            *header.get(16).ok_or("IHDR curto")?,
            *header.get(17).ok_or("IHDR curto")?,
            *header.get(18).ok_or("IHDR curto")?,
            *header.get(19).ok_or("IHDR curto")?,
        ]);
        let h = u32::from_be_bytes([
            *header.get(20).ok_or("IHDR curto")?,
            *header.get(21).ok_or("IHDR curto")?,
            *header.get(22).ok_or("IHDR curto")?,
            *header.get(23).ok_or("IHDR curto")?,
        ]);
        return Ok((w, h));
    }

    if n >= 2 && header.get(..2) == Some([0xFF, 0xD8].as_slice()) {
        reader
            .seek(SeekFrom::Start(2))
            .map_err(|e| format!("falha ao reposicionar leitura JPEG: {e}"))?;
        return parse_jpeg_sof_dimensions(&mut reader);
    }

    Err("formato de imagem não suportado (esperado JPEG ou PNG)".to_owned())
}

fn parse_jpeg_sof_dimensions<R: Read + Seek>(reader: &mut R) -> Result<(u32, u32), String> {
    let mut byte = [0_u8; 1];
    loop {
        if reader.read(&mut byte).map_err(|e| e.to_string())? == 0 {
            break;
        }
        if byte[0] != 0xFF {
            continue;
        }
        loop {
            if reader.read(&mut byte).map_err(|e| e.to_string())? == 0 {
                return Err("marcador JPEG truncado".to_owned());
            }
            if byte[0] != 0xFF {
                break;
            }
        }
        let marker = byte[0];
        if marker == 0xD9 || marker == 0xDA {
            break;
        }
        if marker == 0xD8 || marker == 0x01 || (0xD0..=0xD7).contains(&marker) {
            continue;
        }

        let mut len_bytes = [0_u8; 2];
        reader
            .read_exact(&mut len_bytes)
            .map_err(|e| format!("segmento JPEG inválido: {e}"))?;
        let seg_len = u16::from_be_bytes(len_bytes);
        if seg_len < 2 {
            return Err("comprimento de segmento JPEG inválido".to_owned());
        }

        let is_sof = matches!(
            marker,
            0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF
        );
        if is_sof {
            let mut sof = [0_u8; 5];
            reader
                .read_exact(&mut sof)
                .map_err(|e| format!("frame SOF JPEG truncado: {e}"))?;
            let height = u32::from(u16::from_be_bytes([sof[1], sof[2]]));
            let width = u32::from(u16::from_be_bytes([sof[3], sof[4]]));
            return Ok((width, height));
        }

        let skip = i64::from(seg_len - 2);
        reader
            .seek(SeekFrom::Current(skip))
            .map_err(|e| format!("falha ao avançar segmento JPEG: {e}"))?;
    }

    Err("JPEG sem marcador SOF com dimensões".to_owned())
}

fn validate_size_mb(rel: &str, scope: &str, size_mb: &SizeMb, violations: &mut Vec<String>) {
    match size_mb {
        SizeMb::Float(v) => {
            if !v.is_finite() || *v <= 0.0 {
                violations.push(format!("{rel}: {scope}: `size_mb` deve ser > 0 ({v})"));
            }
        }
        SizeMb::Int(v) => {
            if *v <= 0 {
                violations.push(format!("{rel}: {scope}: `size_mb` deve ser > 0 ({v})"));
            }
        }
        SizeMb::Text(s) => {
            if s != "unknown" {
                violations.push(format!(
                    "{rel}: {scope}: `size_mb` textual inválido `{s}` (apenas \"unknown\")"
                ));
            }
        }
    }
}

fn check_known_license_or_unknown(
    rel: &str,
    scope: &str,
    field: &str,
    val: &str,
    licenses: &LicenseLists,
    violations: &mut Vec<String>,
) {
    if val == "unknown"
        || licenses.permissive.contains(val)
        || licenses.restrictive.contains(val)
        || licenses.review.contains(val)
    {
        return;
    }
    violations.push(format!(
        "{rel}: {scope}: `{field}` = `{val}` não pertence a PERMISSIVE/RESTRICTIVE/REVIEW nem \"unknown\""
    ));
}

fn check_non_empty(rel: &str, scope: &str, field: &str, val: &str, violations: &mut Vec<String>) {
    if val.trim().is_empty() {
        violations.push(format!(
            "{rel}: {scope}: campo `{field}` não pode ser vazio"
        ));
    }
}

fn check_enum(
    rel: &str,
    scope: &str,
    field: &str,
    val: &str,
    allowed: &[&str],
    violations: &mut Vec<String>,
) {
    if !allowed.contains(&val) {
        violations.push(format!(
            "{rel}: {scope}: `{field}` = `{val}` fora de {allowed:?}"
        ));
    }
}

fn check_http_url(
    rel: &str,
    scope: &str,
    field: &str,
    val: &str,
    https_only: bool,
    violations: &mut Vec<String>,
) {
    let ok = if https_only {
        val.starts_with("https://") && val.len() > "https://".len()
    } else {
        (val.starts_with("https://") && val.len() > "https://".len())
            || (val.starts_with("http://") && val.len() > "http://".len())
    };
    if !ok {
        let scheme = if https_only { "https://" } else { "http(s)://" };
        violations.push(format!(
            "{rel}: {scope}: `{field}` deve começar com `{scheme}` (`{val}`)"
        ));
    }
}

fn filename_from_url(url: &str) -> Option<&str> {
    let without_fragment = url.split('#').next().unwrap_or(url);
    let without_query = without_fragment
        .split('?')
        .next()
        .unwrap_or(without_fragment);
    let name = without_query.rsplit('/').next()?;
    if name.is_empty() || name.contains("..") {
        None
    } else {
        Some(name)
    }
}

fn is_valid_id(id: &str) -> bool {
    !id.is_empty()
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn is_valid_sha256_hex(hex: &str) -> bool {
    hex.len() == 64
        && hex
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn is_valid_iso_date(date: &str) -> bool {
    let bytes = date.as_bytes();
    if bytes.len() != 10 {
        return false;
    }
    let Some(y_str) = date.get(0..4) else {
        return false;
    };
    let Some(sep1) = bytes.get(4) else {
        return false;
    };
    let Some(m_str) = date.get(5..7) else {
        return false;
    };
    let Some(sep2) = bytes.get(7) else {
        return false;
    };
    let Some(d_str) = date.get(8..10) else {
        return false;
    };
    if *sep1 != b'-' || *sep2 != b'-' {
        return false;
    }
    let Ok(_year) = y_str.parse::<u16>() else {
        return false;
    };
    let Ok(month) = m_str.parse::<u8>() else {
        return false;
    };
    let Ok(day) = d_str.parse::<u8>() else {
        return false;
    };
    (1..=12).contains(&month) && (1..=31).contains(&day)
}

pub(crate) fn is_safe_fixture_filename(name: &str) -> bool {
    if name.is_empty() || name.contains('/') || name.contains('\\') || name.contains("..") {
        return false;
    }
    Path::new(name).extension().is_some_and(|ext| {
        ext.eq_ignore_ascii_case("jpg")
            || ext.eq_ignore_ascii_case("jpeg")
            || ext.eq_ignore_ascii_case("png")
    })
}

#[cfg(test)]
mod tests {
    use super::{
        filename_from_url, is_valid_id, is_valid_iso_date, is_valid_sha256_hex, stream_sha256,
    };
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn validators_accept_expected_formats() {
        assert!(is_valid_id("blazeface-short-range"));
        assert!(!is_valid_id("BlazeFace"));
        assert!(!is_valid_id(""));

        assert!(is_valid_sha256_hex(
            "0ba9fbfa01b5270c96627c4ef784da859931e02f04419c829e83484087c34e79"
        ));
        assert!(!is_valid_sha256_hex(
            "0BA9FBFA01B5270C96627C4EF784DA859931E02F04419C829E83484087C34E79"
        ));
        assert!(!is_valid_sha256_hex("abc"));

        assert!(is_valid_iso_date("2026-12-15"));
        assert!(!is_valid_iso_date("2026-13-01"));
        assert!(!is_valid_iso_date("15-12-2026"));

        assert_eq!(
            filename_from_url("https://example.com/a/b/model.onnx?download=1"),
            Some("model.onnx")
        );
    }

    #[test]
    fn stream_sha256_enforces_size_limit_and_matches_digest() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let path = std::env::temp_dir().join(format!("vultus-stream-test-{nanos}.bin"));
        fs::write(&path, b"abc").unwrap();

        let (size, digest) = stream_sha256(&path, Some(10)).unwrap();
        assert_eq!(size, 3);
        assert_eq!(
            digest,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert!(stream_sha256(&path, Some(2)).is_err());

        let _ = fs::remove_file(&path);
    }

    #[test]
    fn reject_yellow_ediffiqa_marked_distributable() {
        use super::{
            load_and_validate_licenses, load_and_validate_manifest, load_and_validate_registry,
        };
        use std::path::Path;
        let repo_root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let temp_dir =
            std::env::temp_dir().join(format!("vultus-models-yellow-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&temp_dir);
        fs::create_dir_all(temp_dir.join("models")).unwrap();
        fs::copy(
            repo_root.join("models/licenses.toml"),
            temp_dir.join("models/licenses.toml"),
        )
        .unwrap();
        fs::copy(
            repo_root.join("models/registry.toml"),
            temp_dir.join("models/registry.toml"),
        )
        .unwrap();

        let raw_manifest = fs::read_to_string(repo_root.join("models/manifest.toml")).unwrap();
        let bad_manifest = raw_manifest.replace(
            "id = \"ediffiqa-tiny-2024jun-onnx\"\nmodel = \"ediffiqa-tiny-2024jun\"\nusage = \"internal-poc\"",
            "id = \"ediffiqa-tiny-2024jun-onnx\"\nmodel = \"ediffiqa-tiny-2024jun\"\nusage = \"distributable\"",
        );
        assert_ne!(raw_manifest, bad_manifest);
        fs::write(temp_dir.join("models/manifest.toml"), bad_manifest).unwrap();

        let mut violations = Vec::new();
        let licenses = load_and_validate_licenses(&temp_dir, &mut violations).unwrap();
        let registry = load_and_validate_registry(&temp_dir, &licenses, &mut violations).unwrap();
        load_and_validate_manifest(&temp_dir, &registry, &licenses, &mut violations).unwrap();
        let _ = fs::remove_dir_all(&temp_dir);

        assert!(
            violations
                .iter()
                .any(|v| v.contains("ediffiqa-tiny-2024jun") && v.contains("internal-poc")),
            "esperava violação ADR-0010 para ediffiqa yellow como distributable, obtido {violations:?}"
        );
    }
}
