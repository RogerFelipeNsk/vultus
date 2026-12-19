use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use vultus_core::frame::{FrameRef, PixelFormat, Rotation};
use vultus_core::model::{BoundingBox, FaceDetection, ModelId};
use vultus_core::signals::{QualityAssessment, QualityGate, Score, SignalOrigin};
use vultus_core::template::{AcceptedCapture, Template};
use vultus_infer::blazeface::DetectedFace;
use vultus_infer::consistency::{
    MAX_KEYPOINT_DIST_PX, MIN_CROSS_RUNTIME_IOU, MIN_EMBEDDING_COSINE, check_1to1_sanity,
    check_bbox_iou, check_embedding_cosine, check_keypoints_distance,
    check_single_face_with_keypoints_inside,
};
use vultus_infer::preprocess::Point2f;

use crate::gates::GateCtx;
use crate::models::{resolve_model_artifact, resolve_runtime_dylib};

const WARMUP_ITERS: usize = 20;
const BENCH_ITERS: usize = 200;

#[derive(Deserialize)]
struct ProvenanceFile {
    fixture: Vec<FixtureEntry>,
}

#[derive(Deserialize)]
struct FixtureEntry {
    file: String,
    identity: String,
}

#[derive(Deserialize)]
pub(crate) struct WorkerOutput {
    pub(crate) runtime: String,
    pub(crate) thread_mode: String,
    pub(crate) warmup: usize,
    pub(crate) iterations: usize,
    pub(crate) cold_load_blazeface_ms: f64,
    pub(crate) cold_load_sface_ms: f64,
    pub(crate) preprocess_blazeface_us: StageStats,
    pub(crate) align_umeyama_112_us: StageStats,
    pub(crate) blazeface_infer_us: StageStats,
    pub(crate) sface_infer_us: StageStats,
    pub(crate) e2e_detect_align_embed_us: StageStats,
    #[serde(default)]
    pub(crate) frame_convert_us: StageStats,
    #[serde(default)]
    pub(crate) frame_convert_640x480_us: StageStats,
    #[serde(default)]
    pub(crate) frame_convert_1920x1080_us: StageStats,
    #[serde(default)]
    pub(crate) e2e_detect_align_embed_yuv_us: StageStats,
    #[serde(default)]
    pub(crate) fixtures: Vec<WorkerFixture>,
}

#[derive(Deserialize, Serialize, Clone, Default)]
pub(crate) struct StageStats {
    pub(crate) p50: f64,
    pub(crate) p95: f64,
    pub(crate) p99: f64,
    pub(crate) mean: f64,
}

#[derive(Deserialize)]
pub(crate) struct WorkerFixture {
    file: String,
    bbox: [f32; 4],
    confidence: f32,
    keypoints: [[f32; 2]; 6],
    embedding: Vec<f32>,
}

#[derive(Serialize)]
struct BenchReport {
    schema_version: u32,
    generated_at_unix_s: u64,
    host: HostInfo,
    models: Vec<ModelInfo>,
    runtimes: Vec<RuntimeMeta>,
    benchmarks: Vec<RuntimeBenchEntry>,
    binary_sizes: BinarySizesSection,
    consistency: ConsistencySection,
    sanity_1to1: SanitySection,
}

#[derive(Serialize)]
struct HostInfo {
    host_id: String,
    os: String,
    arch: String,
    cpu_brand: String,
    physical_cores: u64,
    logical_cores: u64,
    rustc_version: String,
}

#[derive(Serialize)]
struct ModelInfo {
    id: String,
    format: String,
    sha256: String,
    size_bytes: u64,
}

#[derive(Serialize)]
struct RuntimeMeta {
    id: String,
    version: String,
    thread_modes: Vec<String>,
    notes: String,
}

#[derive(Serialize)]
struct RuntimeBenchEntry {
    runtime: String,
    thread_mode: String,
    warmup_iterations: usize,
    iterations: usize,
    cold_load_blazeface_ms: f64,
    cold_load_sface_ms: f64,
    peak_rss_bytes: u64,
    preprocess_blazeface_us: StageStats,
    align_umeyama_112_us: StageStats,
    blazeface_infer_us: StageStats,
    sface_infer_us: StageStats,
    e2e_detect_align_embed_us: StageStats,
}

#[derive(Serialize)]
struct BinarySizesSection {
    target: String,
    profile: String,
    items: Vec<BinarySizeItem>,
}

#[derive(Serialize)]
struct BinarySizeItem {
    runtime: String,
    artifact: String,
    stripped_bytes: u64,
    unstripped_or_raw_bytes: Option<u64>,
    note: String,
}

#[derive(Serialize)]
struct ConsistencySection {
    fixtures_count: usize,
    min_bbox_iou: f32,
    max_keypoint_dist_px: f32,
    min_embedding_cosine: f32,
    thresholds: ConsistencyThresholds,
    passed: bool,
}

#[derive(Serialize)]
struct ConsistencyThresholds {
    min_bbox_iou: f32,
    max_keypoint_dist_px: f32,
    min_embedding_cosine: f32,
}

#[derive(Serialize)]
struct SanitySection {
    fixtures: Vec<String>,
    similarity_matrix: Vec<Vec<f32>>,
    identities: Vec<SanityIdentityEntry>,
    passed: bool,
}

#[derive(Serialize)]
struct SanityIdentityEntry {
    identity: String,
    genuine_similarity: f32,
    max_impostor_similarity: f32,
    margin: f32,
    passed: bool,
}

pub(crate) struct TempDirGuard {
    pub(crate) path: PathBuf,
}

impl TempDirGuard {
    pub(crate) fn create(prefix: &str) -> Result<Self, String> {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let path = std::env::temp_dir().join(format!("{prefix}-{}-{nanos}", std::process::id()));
        fs::create_dir_all(&path).map_err(|e| {
            format!(
                "falha ao criar diretório temporário {}: {e}",
                path.display()
            )
        })?;
        Ok(Self { path })
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

/// Executes the host inference benchmark (`ort` + `tract`), consistency checks, 1:1 sanity
/// matrix, and release stripped binary size probes (`AC2`–`AC7`, `G3`).
#[allow(clippy::too_many_lines)]
pub fn run_bench_runtime(ctx: &GateCtx) -> Result<(), String> {
    let bf = resolve_model_artifact(&ctx.repo_root, "blazeface-short-range-onnx")?;
    let sf = resolve_model_artifact(&ctx.repo_root, "sface-2021dec-onnx")?;
    let dylib_path = resolve_runtime_dylib(&ctx.repo_root, "onnxruntime-macos-arm64")?;

    if !bf.path.is_file() {
        return Err(format!(
            "BlazeFace ONNX ausente em {}; rode `cargo xtask fetch-models && cargo xtask convert-models`",
            bf.path.display()
        ));
    }
    if !sf.path.is_file() {
        return Err(format!(
            "SFace ONNX ausente em {}; rode `cargo xtask fetch-models`",
            sf.path.display()
        ));
    }

    let prov_raw = fs::read_to_string(ctx.repo_root.join("bench/fixtures/faces/PROVENANCE.toml"))
        .map_err(|e| format!("falha ao ler PROVENANCE.toml: {e}"))?;
    let prov: ProvenanceFile =
        toml::from_str(&prov_raw).map_err(|e| format!("PROVENANCE.toml inválido: {e}"))?;

    let temp = TempDirGuard::create("vultus-bench-runtime")?;
    let frames_dir = temp.path.join("frames");
    let frame_names = prepare_raw_frames(&ctx.repo_root, &prov.fixture, &frames_dir)?;

    build_release_bin(&ctx.repo_root, "bench_worker", &["--all-features"])?;
    build_release_bin(
        &ctx.repo_root,
        "size_probe_ort",
        &["--no-default-features", "--features", "rt-ort"],
    )?;
    build_release_bin(
        &ctx.repo_root,
        "size_probe_tract",
        &["--no-default-features", "--features", "rt-tract"],
    )?;

    let worker_bin = ctx.repo_root.join("target/release/bench_worker");
    let frames_arg = frame_names.join(",");

    let mut worker_runs = Vec::new();
    for (rt, th) in [("ort", "1"), ("ort", "default"), ("tract", "1")] {
        let out_json = temp.path.join(format!("worker_{rt}_{th}.json"));
        let rss_bytes = run_worker_with_rss(
            &worker_bin,
            rt,
            th,
            &bf.path,
            &bf.sha256_hex,
            &sf.path,
            &sf.sha256_hex,
            &dylib_path,
            &frames_dir,
            &frames_arg,
            &out_json,
        )?;
        let raw = fs::read_to_string(&out_json)
            .map_err(|e| format!("falha ao ler saída do worker {}: {e}", out_json.display()))?;
        let parsed: WorkerOutput = serde_json::from_str(&raw)
            .map_err(|e| format!("JSON inválido do worker ({rt}/{th}): {e}"))?;
        worker_runs.push((parsed, rss_bytes));
    }

    let ort_single = worker_runs
        .iter()
        .find(|(w, _)| w.runtime == "ort" && w.thread_mode == "1_thread")
        .map(|(w, _)| w)
        .ok_or("resultado ort 1_thread ausente")?;
    let tract_single = worker_runs
        .iter()
        .find(|(w, _)| w.runtime == "tract" && w.thread_mode == "1_thread")
        .map(|(w, _)| w)
        .ok_or("resultado tract 1_thread ausente")?;

    let consistency = verify_consistency(&prov.fixture, ort_single, tract_single)?;
    let sanity = verify_1to1_sanity(&prov.fixture, ort_single)?;
    let binary_sizes = measure_binary_sizes(&ctx.repo_root, &dylib_path, &temp.path)?;
    let host = collect_host_info();

    let benchmarks: Vec<RuntimeBenchEntry> = worker_runs
        .iter()
        .map(|(w, rss)| RuntimeBenchEntry {
            runtime: w.runtime.clone(),
            thread_mode: w.thread_mode.clone(),
            warmup_iterations: w.warmup,
            iterations: w.iterations,
            cold_load_blazeface_ms: w.cold_load_blazeface_ms,
            cold_load_sface_ms: w.cold_load_sface_ms,
            peak_rss_bytes: *rss,
            preprocess_blazeface_us: w.preprocess_blazeface_us.clone(),
            align_umeyama_112_us: w.align_umeyama_112_us.clone(),
            blazeface_infer_us: w.blazeface_infer_us.clone(),
            sface_infer_us: w.sface_infer_us.clone(),
            e2e_detect_align_embed_us: w.e2e_detect_align_embed_us.clone(),
        })
        .collect();

    let now_s = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());

    let host_id = host.host_id.clone();
    let report = BenchReport {
        schema_version: 1,
        generated_at_unix_s: now_s,
        host,
        models: vec![
            ModelInfo {
                id: "blazeface-short-range-onnx".to_owned(),
                format: "onnx".to_owned(),
                sha256: bf.sha256_hex,
                size_bytes: bf.size_bytes,
            },
            ModelInfo {
                id: "sface-2021dec-onnx".to_owned(),
                format: "onnx".to_owned(),
                sha256: sf.sha256_hex,
                size_bytes: sf.size_bytes,
            },
        ],
        runtimes: vec![
            RuntimeMeta {
                id: "ort".to_owned(),
                version: "ort 2.0.0-rc.15 / onnxruntime 1.31.1 (CPU)".to_owned(),
                thread_modes: vec!["1_thread".to_owned(), "default_threads".to_owned()],
                notes: "Carregamento dinâmico via load-dynamic (MIT)".to_owned(),
            },
            RuntimeMeta {
                id: "tract".to_owned(),
                version: "tract-onnx 0.23.11 (CPU pure-Rust)".to_owned(),
                thread_modes: vec!["1_thread".to_owned()],
                notes: "Sem feature multithread-mm, tract executa sempre em 1 thread".to_owned(),
            },
        ],
        benchmarks,
        binary_sizes,
        consistency,
        sanity_1to1: sanity,
    };

    let out_dir = ctx.repo_root.join("bench/results/T05b");
    fs::create_dir_all(&out_dir)
        .map_err(|e| format!("falha ao criar {}: {e}", out_dir.display()))?;
    let json_path = out_dir.join(format!("{host_id}.json"));
    let json_pretty = serde_json::to_string_pretty(&report)
        .map_err(|e| format!("falha ao serializar JSON: {e}"))?;
    fs::write(&json_path, format!("{json_pretty}\n"))
        .map_err(|e| format!("falha ao escrever {}: {e}", json_path.display()))?;

    print_terminal_summary(&report, &json_path);
    Ok(())
}

pub(crate) fn load_fixture_names(repo_root: &Path) -> Result<Vec<String>, String> {
    let prov_raw = fs::read_to_string(repo_root.join("bench/fixtures/faces/PROVENANCE.toml"))
        .map_err(|e| format!("falha ao ler PROVENANCE.toml: {e}"))?;
    let prov: ProvenanceFile =
        toml::from_str(&prov_raw).map_err(|e| format!("PROVENANCE.toml inválido: {e}"))?;
    Ok(prov.fixture.into_iter().map(|f| f.file).collect())
}

pub(crate) fn prepare_raw_frames_from_names(
    repo_root: &Path,
    names: &[String],
    frames_dir: &Path,
) -> Result<(), String> {
    fs::create_dir_all(frames_dir)
        .map_err(|e| format!("falha ao criar {}: {e}", frames_dir.display()))?;

    for file in names {
        let img_path = repo_root.join("bench/fixtures/faces").join(file);
        let img = image::open(&img_path)
            .map_err(|e| {
                format!(
                    "falha ao decodificar {}: {e} (rode `cargo xtask fetch-fixtures`)",
                    img_path.display()
                )
            })?
            .to_rgb8();
        let (w, h) = img.dimensions();
        let mut raw = Vec::with_capacity(8 + img.as_raw().len());
        raw.extend_from_slice(&w.to_le_bytes());
        raw.extend_from_slice(&h.to_le_bytes());
        raw.extend_from_slice(img.as_raw());
        fs::write(frames_dir.join(format!("{file}.rgb")), &raw)
            .map_err(|e| format!("falha ao gravar frame temporário: {e}"))?;
    }
    Ok(())
}

fn prepare_raw_frames(
    repo_root: &Path,
    fixtures: &[FixtureEntry],
    frames_dir: &Path,
) -> Result<Vec<String>, String> {
    let names: Vec<String> = fixtures.iter().map(|f| f.file.clone()).collect();
    prepare_raw_frames_from_names(repo_root, &names, frames_dir)?;
    Ok(names)
}

pub(crate) fn build_release_bin(
    repo_root: &Path,
    bin_name: &str,
    feature_args: &[&str],
) -> Result<(), String> {
    let mut args = vec![
        "build",
        "--release",
        "-p",
        "vultus-infer",
        "--bin",
        bin_name,
    ];
    args.extend_from_slice(feature_args);
    println!("$ cargo {}", args.join(" "));
    let status = Command::new("cargo")
        .args(&args)
        .current_dir(repo_root)
        .status()
        .map_err(|e| format!("falha ao compilar `{bin_name}`: {e}"))?;
    if !status.success() {
        return Err(format!("`cargo build` de `{bin_name}` falhou ({status})"));
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn run_worker_with_rss(
    worker_bin: &Path,
    runtime: &str,
    threads: &str,
    bf_path: &Path,
    bf_sha: &str,
    sf_path: &Path,
    sf_sha: &str,
    dylib_path: &Path,
    frames_dir: &Path,
    frames_arg: &str,
    out_json: &Path,
) -> Result<u64, String> {
    let args = [
        "--runtime",
        runtime,
        "--threads",
        threads,
        "--blazeface",
        &bf_path.to_string_lossy(),
        "--bf-sha",
        bf_sha,
        "--sface",
        &sf_path.to_string_lossy(),
        "--sf-sha",
        sf_sha,
        "--dylib",
        &dylib_path.to_string_lossy(),
        "--frames-dir",
        &frames_dir.to_string_lossy(),
        "--frames",
        frames_arg,
        "--warmup",
        &WARMUP_ITERS.to_string(),
        "--iterations",
        &BENCH_ITERS.to_string(),
        "--out",
        &out_json.to_string_lossy(),
    ];

    if cfg!(target_os = "macos") {
        let output = Command::new("/usr/bin/time")
            .arg("-l")
            .arg(worker_bin)
            .args(args)
            .output()
            .map_err(|e| format!("falha ao executar worker ({runtime}/{threads}): {e}"))?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let worker_err =
                fs::read_to_string("/tmp/vultus_bench_worker_last_error.txt").unwrap_or_default();
            return Err(format!(
                "worker ({runtime}/{threads}) saiu com {}: {} {}",
                output.status,
                stderr.trim(),
                worker_err.trim()
            ));
        }

        let stderr = String::from_utf8_lossy(&output.stderr);
        parse_macos_max_rss(&stderr).ok_or_else(|| {
            format!("não foi possível extrair `maximum resident set size` de:\n{stderr}")
        })
    } else {
        let time_v = Command::new("/usr/bin/time")
            .arg("-v")
            .arg(worker_bin)
            .args(args)
            .output();
        match time_v {
            Ok(output) if output.status.success() => {
                let stderr = String::from_utf8_lossy(&output.stderr);
                if let Some(bytes) = parse_linux_max_rss(&stderr) {
                    return Ok(bytes);
                }
                Ok(0)
            }
            Ok(output) => {
                let stderr = String::from_utf8_lossy(&output.stderr);
                let worker_err = fs::read_to_string("/tmp/vultus_bench_worker_last_error.txt")
                    .unwrap_or_default();
                Err(format!(
                    "worker ({runtime}/{threads}) saiu com {}: {} {}",
                    output.status,
                    stderr.trim(),
                    worker_err.trim()
                ))
            }
            Err(_) => {
                let output = Command::new(worker_bin)
                    .args(args)
                    .output()
                    .map_err(|e| format!("falha ao executar worker ({runtime}/{threads}): {e}"))?;
                if !output.status.success() {
                    let stderr = String::from_utf8_lossy(&output.stderr);
                    return Err(format!(
                        "worker ({runtime}/{threads}) saiu com {}: {}",
                        output.status,
                        stderr.trim()
                    ));
                }
                Ok(0)
            }
        }
    }
}

fn parse_linux_max_rss(stderr: &str) -> Option<u64> {
    for line in stderr.lines() {
        if line.contains("Maximum resident set size") {
            let kib = line.split_whitespace().last()?.parse::<u64>().ok()?;
            return Some(kib.saturating_mul(1024));
        }
    }
    None
}

fn parse_macos_max_rss(stderr: &str) -> Option<u64> {
    for line in stderr.lines() {
        if line.contains("maximum resident set size") {
            return line.split_whitespace().next()?.parse::<u64>().ok();
        }
    }
    None
}

fn worker_fixture_to_detected(
    fx: &WorkerFixture,
    origin: &SignalOrigin,
) -> Result<DetectedFace, String> {
    let bbox = BoundingBox::new(fx.bbox[0], fx.bbox[1], fx.bbox[2], fx.bbox[3])
        .map_err(|e| format!("bbox inválida em {}: {e}", fx.file))?;
    let score = Score::new(fx.confidence.clamp(0.0, 1.0))
        .map_err(|e| format!("score inválido em {}: {e}", fx.file))?;
    let kps = [
        Point2f::new(fx.keypoints[0][0], fx.keypoints[0][1]),
        Point2f::new(fx.keypoints[1][0], fx.keypoints[1][1]),
        Point2f::new(fx.keypoints[2][0], fx.keypoints[2][1]),
        Point2f::new(fx.keypoints[3][0], fx.keypoints[3][1]),
        Point2f::new(fx.keypoints[4][0], fx.keypoints[4][1]),
        Point2f::new(fx.keypoints[5][0], fx.keypoints[5][1]),
    ];
    Ok(DetectedFace {
        detection: FaceDetection::new(bbox, score, origin.clone()),
        keypoints: kps,
    })
}

fn verify_consistency(
    fixtures: &[FixtureEntry],
    ort: &WorkerOutput,
    tract: &WorkerOutput,
) -> Result<ConsistencySection, String> {
    let bf_id = ModelId::new("blazeface-short-range", "v1").map_err(|e| e.to_string())?;
    let origin = SignalOrigin::Model(bf_id);
    let mut min_iou = f32::INFINITY;
    let mut max_kp = 0.0_f32;
    let mut min_cos = f32::INFINITY;

    for fix in fixtures {
        let fx_ort = ort
            .fixtures
            .iter()
            .find(|f| f.file == fix.file)
            .ok_or_else(|| format!("fixture `{}` ausente na saída ort", fix.file))?;
        let fx_tract = tract
            .fixtures
            .iter()
            .find(|f| f.file == fix.file)
            .ok_or_else(|| format!("fixture `{}` ausente na saída tract", fix.file))?;

        let d_ort = worker_fixture_to_detected(fx_ort, &origin)?;
        let d_tract = worker_fixture_to_detected(fx_tract, &origin)?;

        check_single_face_with_keypoints_inside(&fix.file, std::slice::from_ref(&d_ort))?;
        check_single_face_with_keypoints_inside(&fix.file, std::slice::from_ref(&d_tract))?;

        let iou = check_bbox_iou(
            &fix.file,
            d_ort.detection.bbox(),
            d_tract.detection.bbox(),
            MIN_CROSS_RUNTIME_IOU,
        )?;
        let kp_d = check_keypoints_distance(
            &fix.file,
            &d_ort.keypoints,
            &d_tract.keypoints,
            MAX_KEYPOINT_DIST_PX,
        )?;
        let cos = check_embedding_cosine(
            &fix.file,
            &fx_ort.embedding,
            &fx_tract.embedding,
            MIN_EMBEDDING_COSINE,
        )?;

        min_iou = min_iou.min(iou);
        max_kp = max_kp.max(kp_d);
        min_cos = min_cos.min(cos);
    }

    Ok(ConsistencySection {
        fixtures_count: fixtures.len(),
        min_bbox_iou: min_iou,
        max_keypoint_dist_px: max_kp,
        min_embedding_cosine: min_cos,
        thresholds: ConsistencyThresholds {
            min_bbox_iou: MIN_CROSS_RUNTIME_IOU,
            max_keypoint_dist_px: MAX_KEYPOINT_DIST_PX,
            min_embedding_cosine: MIN_EMBEDDING_COSINE,
        },
        passed: true,
    })
}

fn verify_1to1_sanity(
    fixtures: &[FixtureEntry],
    ort: &WorkerOutput,
) -> Result<SanitySection, String> {
    let sf_id = ModelId::new("sface-2021dec", "2021dec").map_err(|e| e.to_string())?;
    let dummy_buf = [0_u8; 4 * 4 * 3];
    let frame = FrameRef::from_contiguous(4, 4, PixelFormat::Rgb8, &dummy_buf, Rotation::Deg0, 1)
        .map_err(|e| e.to_string())?;
    let gate = QualityGate::new(Score::new(0.5).map_err(|e| e.to_string())?);
    let qa = QualityAssessment::new(
        Score::new(0.9).map_err(|e| e.to_string())?,
        vec![],
        SignalOrigin::Heuristic,
    );
    let cap = AcceptedCapture::try_new(qa, &frame, &gate).map_err(|e| e.to_string())?;

    let mut templates = Vec::with_capacity(fixtures.len());
    for fix in fixtures {
        let fx = ort
            .fixtures
            .iter()
            .find(|f| f.file == fix.file)
            .ok_or_else(|| format!("fixture `{}` ausente", fix.file))?;
        let tpl = Template::from_accepted_capture(&cap, sf_id.clone(), fx.embedding.clone())
            .map_err(|e| e.to_string())?;
        templates.push((fix.file.as_str(), fix.identity.as_str(), tpl));
    }
    let refs: Vec<(&str, &str, &Template)> =
        templates.iter().map(|(f, id, t)| (*f, *id, t)).collect();
    let report = check_1to1_sanity(&refs)?;

    Ok(SanitySection {
        fixtures: report.fixture_names,
        similarity_matrix: report.matrix,
        identities: report
            .identities
            .into_iter()
            .map(|i| SanityIdentityEntry {
                identity: i.identity,
                genuine_similarity: i.genuine_similarity,
                max_impostor_similarity: i.max_impostor_similarity,
                margin: i.margin,
                passed: i.passed,
            })
            .collect(),
        passed: true,
    })
}

fn measure_binary_sizes(
    repo_root: &Path,
    dylib_path: &Path,
    temp_dir: &Path,
) -> Result<BinarySizesSection, String> {
    let tract_bin = repo_root.join("target/release/size_probe_tract");
    let ort_bin = repo_root.join("target/release/size_probe_ort");

    let tract_bytes = fs::metadata(&tract_bin)
        .map_err(|e| format!("falha ao inspecionar {}: {e}", tract_bin.display()))?
        .len();
    let ort_bin_bytes = fs::metadata(&ort_bin)
        .map_err(|e| format!("falha ao inspecionar {}: {e}", ort_bin.display()))?
        .len();
    let dylib_raw_bytes = fs::metadata(dylib_path)
        .map_err(|e| format!("falha ao inspecionar {}: {e}", dylib_path.display()))?
        .len();

    let dylib_stripped_copy = temp_dir.join("libonnxruntime.stripped.dylib");
    fs::copy(dylib_path, &dylib_stripped_copy)
        .map_err(|e| format!("falha ao copiar dylib para strip: {e}"))?;
    let _ = Command::new("strip")
        .arg("-x")
        .arg(&dylib_stripped_copy)
        .status();
    let dylib_stripped_bytes = fs::metadata(&dylib_stripped_copy)
        .map_err(|e| format!("falha ao medir dylib stripped: {e}"))?
        .len();

    Ok(BinarySizesSection {
        target: format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH),
        profile: "release (lto=fat, codegen-units=1, opt-level=3, strip=symbols)".to_owned(),
        items: vec![
            BinarySizeItem {
                runtime: "tract".to_owned(),
                artifact: "size_probe_tract".to_owned(),
                stripped_bytes: tract_bytes,
                unstripped_or_raw_bytes: None,
                note: "Binário Rust standalone puro (sem dylib externa)".to_owned(),
            },
            BinarySizeItem {
                runtime: "ort".to_owned(),
                artifact: "size_probe_ort (wrapper Rust)".to_owned(),
                stripped_bytes: ort_bin_bytes,
                unstripped_or_raw_bytes: None,
                note: "Binário wrapper com `load-dynamic` (requer libonnxruntime)".to_owned(),
            },
            BinarySizeItem {
                runtime: "ort".to_owned(),
                artifact: "libonnxruntime.1.31.1.dylib".to_owned(),
                stripped_bytes: dylib_stripped_bytes,
                unstripped_or_raw_bytes: Some(dylib_raw_bytes),
                note: "Dylib oficial Microsoft ORT 1.31.1 (stripped via `strip -x` em cópia temporária)".to_owned(),
            },
        ],
    })
}

fn collect_host_info() -> HostInfo {
    let os = std::env::consts::OS.to_owned();
    let arch = std::env::consts::ARCH.to_owned();
    let cpu_brand = sysctl_str("machdep.cpu.brand_string").unwrap_or_else(|| "unknown".to_owned());
    let physical_cores = sysctl_u64("hw.physicalcpu").unwrap_or(0);
    let logical_cores = sysctl_u64("hw.logicalcpu").unwrap_or(0);
    let rustc_version = Command::new("rustc")
        .arg("--version")
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map_or_else(|| "unknown".to_owned(), |s| s.trim().to_owned());

    HostInfo {
        host_id: format!("{os}-{arch}"),
        os,
        arch,
        cpu_brand,
        physical_cores,
        logical_cores,
        rustc_version,
    }
}

fn sysctl_str(key: &str) -> Option<String> {
    let out = Command::new("sysctl").args(["-n", key]).output().ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

fn sysctl_u64(key: &str) -> Option<u64> {
    sysctl_str(key)?.parse::<u64>().ok()
}

fn print_terminal_summary(report: &BenchReport, json_path: &Path) {
    println!();
    println!("=== Vultus T05b Benchmark ({}) ===", report.host.cpu_brand);
    println!(
        "{:<8} | {:<15} | {:>7} | {:>7} | {:>8} | {:>8} | {:>8} | {:>8} | {:>8}",
        "runtime",
        "threads",
        "cold_bf",
        "cold_sf",
        "bf_p50",
        "sf_p50",
        "e2e_p50",
        "e2e_p95",
        "rss_mb"
    );
    println!(
        "{:-<8}-+-{:-<15}-+-{:-<7}-+-{:-<7}-+-{:-<8}-+-{:-<8}-+-{:-<8}-+-{:-<8}-+-{:-<8}",
        "", "", "", "", "", "", "", "", ""
    );
    for b in &report.benchmarks {
        #[allow(clippy::cast_precision_loss)]
        let rss_mb = b.peak_rss_bytes as f64 / (1024.0 * 1024.0);
        println!(
            "{:<8} | {:<15} | {:>5.2}ms | {:>5.2}ms | {:>6.2}ms | {:>6.2}ms | {:>6.2}ms | {:>6.2}ms | {:>6.1}MB",
            b.runtime,
            b.thread_mode,
            b.cold_load_blazeface_ms,
            b.cold_load_sface_ms,
            b.blazeface_infer_us.p50 / 1000.0,
            b.sface_infer_us.p50 / 1000.0,
            b.e2e_detect_align_embed_us.p50 / 1000.0,
            b.e2e_detect_align_embed_us.p95 / 1000.0,
            rss_mb
        );
    }

    println!();
    println!(
        "Consistência ort vs tract (N={}): min_IoU={:.4} (>={:.2}), max_kp_dist={:.3}px (<={:.1}), min_cos={:.6} (>={:.3})",
        report.consistency.fixtures_count,
        report.consistency.min_bbox_iou,
        report.consistency.thresholds.min_bbox_iou,
        report.consistency.max_keypoint_dist_px,
        report.consistency.thresholds.max_keypoint_dist_px,
        report.consistency.min_embedding_cosine,
        report.consistency.thresholds.min_embedding_cosine
    );
    for id in &report.sanity_1to1.identities {
        println!(
            "Sanidade 1:1 {}: genuine={:.4}, max_impostor={:.4}, margin=+{:.4}",
            id.identity, id.genuine_similarity, id.max_impostor_similarity, id.margin
        );
    }
    println!();
    for item in &report.binary_sizes.items {
        #[allow(clippy::cast_precision_loss)]
        let mb = item.stripped_bytes as f64 / (1024.0 * 1024.0);
        let mut extra = String::new();
        if let Some(raw) = item.unstripped_or_raw_bytes {
            #[allow(clippy::cast_precision_loss)]
            let raw_mb = raw as f64 / (1024.0 * 1024.0);
            let _ = write!(extra, " (raw {raw_mb:.2} MB)");
        }
        println!(
            "Tamanho [{}]: {} -> {} B ({mb:.2} MB){extra}",
            item.runtime, item.artifact, item.stripped_bytes
        );
    }
    println!("\nResultado gravado em {}", json_path.display());
}
