//! Release-mode worker binary spawned per `(runtime, thread_config)` by `cargo xtask bench-runtime`
//! to collect isolated latency percentiles and per-fixture outputs.

#![forbid(unsafe_code)]
#![deny(
    clippy::indexing_slicing,
    clippy::float_cmp_const,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss
)]

use std::fmt::Write as _;
use std::fs;
use std::hint::black_box;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
#[cfg(feature = "bench-fault-inject")]
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use vultus_core::frame::{FramePlanes, FrameRef, PixelFormat, Rotation, YuvRange};
use vultus_core::model::{FaceEmbedder, ModelDescriptor, ModelId, ModelTask};
use vultus_infer::ThreadConfig;
use vultus_infer::align::{align_face_112x112, align_face_112x112_into};
use vultus_infer::blazeface::{
    BLAZEFACE_INPUT_SIZE, BlazeFaceScratch, DEFAULT_IOU_THRESHOLD, DEFAULT_SCORE_THRESHOLD,
    DetectedFace, decode_and_nms, generate_short_range_anchors,
};
use vultus_infer::ort_rt::{OrtBlazeFaceDetector, OrtSfaceEmbedder};
use vultus_infer::preprocess::{
    ChannelOrder, Normalization, Point2f, preprocess_letterbox_nchw,
    preprocess_letterbox_nchw_into, preprocess_letterbox_nchw_with_filter,
};
use vultus_infer::tract_rt::{TractBlazeFaceDetector, TractSfaceEmbedder};
use vultus_infer::yuv::{FrameScratch, OrientationTransform, convert_frame_to_rgb_into};

#[derive(Clone, Copy, PartialEq, Eq)]
enum StopAfter {
    Empty,
    Frames,
    LoadBlazeface,
    LoadSfaceOnly,
    LoadSface,
    FirstInfer,
    Steady,
}

impl StopAfter {
    fn parse(raw: &str) -> Result<Self, String> {
        match raw {
            "empty" => Ok(Self::Empty),
            "frames" => Ok(Self::Frames),
            "load-blazeface" => Ok(Self::LoadBlazeface),
            "load-sface-only" => Ok(Self::LoadSfaceOnly),
            "load-sface" => Ok(Self::LoadSface),
            "first-infer" => Ok(Self::FirstInfer),
            "steady" => Ok(Self::Steady),
            other => Err(format!("--stop-after inválido: {other}")),
        }
    }
}

struct Config {
    runtime: String,
    threads: ThreadConfig,
    bf_path: PathBuf,
    bf_sha: [u8; 32],
    sf_path: PathBuf,
    sf_sha: [u8; 32],
    dylib_path: PathBuf,
    frames_dir: PathBuf,
    frame_names: Vec<String>,
    warmup: usize,
    iterations: usize,
    out_path: PathBuf,
    stop_after: StopAfter,
    pause_ms: u64,
}

struct RawFrame {
    name: String,
    width: u32,
    height: u32,
    rgb: Vec<u8>,
}

struct FixtureResult {
    name: String,
    face: DetectedFace,
    embedding: Vec<f32>,
}

struct SummaryStats {
    p50: f64,
    p95: f64,
    p99: f64,
    mean: f64,
}

enum RuntimePair {
    Ort(OrtBlazeFaceDetector, OrtSfaceEmbedder),
    Tract(TractBlazeFaceDetector, TractSfaceEmbedder),
}

impl RuntimePair {
    fn infer_bf_raw(&self, nchw: &[f32]) -> Result<(Vec<f32>, Vec<f32>), String> {
        match self {
            Self::Ort(det, _) => det.infer_raw(nchw).map_err(|e| e.to_string()),
            Self::Tract(det, _) => det.infer_raw(nchw).map_err(|e| e.to_string()),
        }
    }

    fn detect_with_kps(&self, frame: &FrameRef<'_>) -> Result<Vec<DetectedFace>, String> {
        match self {
            Self::Ort(det, _) => det.detect_with_keypoints(frame).map_err(|e| e.to_string()),
            Self::Tract(det, _) => det.detect_with_keypoints(frame).map_err(|e| e.to_string()),
        }
    }

    fn detect_with_kps_scratch(
        &self,
        frame: &FrameRef<'_>,
        fs: &mut FrameScratch,
        bfs: &mut BlazeFaceScratch,
    ) -> Result<Vec<DetectedFace>, String> {
        match self {
            Self::Ort(det, _) => det
                .detect_with_keypoints_with_scratch(frame, fs, bfs)
                .map_err(|e| e.to_string()),
            Self::Tract(det, _) => det
                .detect_with_keypoints_with_scratch(frame, fs, bfs)
                .map_err(|e| e.to_string()),
        }
    }

    fn embed_with_kps_scratch(
        &self,
        frame: &FrameRef<'_>,
        kps: &[Point2f; 6],
        fs: &mut FrameScratch,
    ) -> Result<Vec<f32>, String> {
        let model_id = match self {
            Self::Ort(_, emb) => emb.descriptor().id().clone(),
            Self::Tract(_, emb) => emb.descriptor().id().clone(),
        };
        align_face_112x112_into(frame, kps, ChannelOrder::Bgr, &model_id, &mut fs.align_nchw)
            .map_err(|e| e.to_string())?;
        self.infer_sf_aligned(&fs.align_nchw)
    }

    fn infer_sf_aligned(&self, nchw_bgr_112: &[f32]) -> Result<Vec<f32>, String> {
        #[cfg(feature = "bench-fault-inject")]
        maybe_inject_embed_delay();
        match self {
            Self::Ort(_, emb) => emb
                .embed_aligned_nchw(nchw_bgr_112)
                .map_err(|e| e.to_string()),
            Self::Tract(_, emb) => emb
                .embed_aligned_nchw(nchw_bgr_112)
                .map_err(|e| e.to_string()),
        }
    }
}

#[cfg(feature = "bench-fault-inject")]
fn maybe_inject_embed_delay() {
    static DELAY: OnceLock<Option<Duration>> = OnceLock::new();
    let delay = DELAY.get_or_init(|| {
        std::env::var("VULTUS_BENCH_INJECT_EMBED_DELAY_MS")
            .ok()
            .and_then(|s| s.trim().parse::<u64>().ok())
            .filter(|&ms| ms > 0)
            .map(Duration::from_millis)
    });
    if let Some(dur) = *delay {
        std::thread::sleep(dur);
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            let _ = fs::write("/tmp/vultus_bench_worker_last_error.txt", err);
            ExitCode::FAILURE
        }
    }
}

enum LoadedDet {
    Ort(OrtBlazeFaceDetector),
    Tract(TractBlazeFaceDetector),
}

enum LoadedEmb {
    Ort(OrtSfaceEmbedder),
    Tract(TractSfaceEmbedder),
}

fn load_detector(cfg: &Config, bf_desc: ModelDescriptor) -> Result<(LoadedDet, f64), String> {
    match cfg.runtime.as_str() {
        "ort" => {
            let t0 = Instant::now();
            let det =
                OrtBlazeFaceDetector::load(&cfg.bf_path, &cfg.dylib_path, bf_desc, cfg.threads)
                    .map_err(|e| e.to_string())?;
            Ok((LoadedDet::Ort(det), t0.elapsed().as_secs_f64() * 1000.0))
        }
        "tract" => {
            let t0 = Instant::now();
            let det = TractBlazeFaceDetector::load(&cfg.bf_path, bf_desc, cfg.threads)
                .map_err(|e| e.to_string())?;
            Ok((LoadedDet::Tract(det), t0.elapsed().as_secs_f64() * 1000.0))
        }
        other => Err(format!("runtime desconhecido: {other}")),
    }
}

fn load_embedder(cfg: &Config, sf_desc: ModelDescriptor) -> Result<(LoadedEmb, f64), String> {
    match cfg.runtime.as_str() {
        "ort" => {
            let t1 = Instant::now();
            let emb = OrtSfaceEmbedder::load(&cfg.sf_path, &cfg.dylib_path, sf_desc, cfg.threads)
                .map_err(|e| e.to_string())?;
            Ok((LoadedEmb::Ort(emb), t1.elapsed().as_secs_f64() * 1000.0))
        }
        "tract" => {
            let t1 = Instant::now();
            let emb = TractSfaceEmbedder::load(&cfg.sf_path, sf_desc, cfg.threads)
                .map_err(|e| e.to_string())?;
            Ok((LoadedEmb::Tract(emb), t1.elapsed().as_secs_f64() * 1000.0))
        }
        other => Err(format!("runtime desconhecido: {other}")),
    }
}

fn combine_pair(det: LoadedDet, emb: LoadedEmb) -> Result<RuntimePair, String> {
    match (det, emb) {
        (LoadedDet::Ort(d), LoadedEmb::Ort(e)) => Ok(RuntimePair::Ort(d, e)),
        (LoadedDet::Tract(d), LoadedEmb::Tract(e)) => Ok(RuntimePair::Tract(d, e)),
        _ => Err("incompatibilidade entre detector e embedder".to_owned()),
    }
}

struct CollectedFixtures {
    results: Vec<FixtureResult>,
    det_inputs: Vec<Vec<f32>>,
    emb_inputs: Vec<Vec<f32>>,
}

fn collect_fixture_outputs(
    pair: &RuntimePair,
    frames: &[RawFrame],
    bf_id: &ModelId,
    sf_id: &ModelId,
) -> Result<CollectedFixtures, String> {
    let anchors = generate_short_range_anchors();
    let mut fixture_results = Vec::with_capacity(frames.len());
    let mut det_inputs = Vec::with_capacity(frames.len());
    let mut emb_inputs = Vec::with_capacity(frames.len());

    for (idx, rf) in frames.iter().enumerate() {
        let frame = FrameRef::from_contiguous(
            rf.width,
            rf.height,
            PixelFormat::Rgb8,
            &rf.rgb,
            Rotation::Deg0,
            u64::try_from(idx + 1).unwrap_or(1),
        )
        .map_err(|e| e.to_string())?;

        let (nchw_bf, tf) = preprocess_letterbox_nchw(
            &frame,
            BLAZEFACE_INPUT_SIZE,
            BLAZEFACE_INPUT_SIZE,
            ChannelOrder::Rgb,
            Normalization::MinusOneToOne,
            bf_id,
        )
        .map_err(|e| e.to_string())?;
        let (reg, cls) = pair.infer_bf_raw(&nchw_bf)?;
        let faces = decode_and_nms(
            &reg,
            &cls,
            &anchors,
            &tf,
            bf_id,
            DEFAULT_SCORE_THRESHOLD,
            DEFAULT_IOU_THRESHOLD,
        )
        .map_err(|e| e.to_string())?;
        let face = faces
            .first()
            .cloned()
            .ok_or_else(|| format!("nenhum rosto detectado em {}", rf.name))?;
        let aligned =
            align_face_112x112(&frame, &face.keypoints, sf_id).map_err(|e| e.to_string())?;
        let embedding = pair.infer_sf_aligned(&aligned)?;

        det_inputs.push(nchw_bf);
        emb_inputs.push(aligned);
        fixture_results.push(FixtureResult {
            name: rf.name.clone(),
            face,
            embedding,
        });
    }

    Ok(CollectedFixtures {
        results: fixture_results,
        det_inputs,
        emb_inputs,
    })
}

#[allow(clippy::too_many_lines)]
fn run() -> Result<(), String> {
    let cfg = parse_args()?;
    if cfg.stop_after == StopAfter::Empty {
        return Ok(());
    }
    let frames = load_raw_frames(&cfg.frames_dir, &cfg.frame_names)?;
    if frames.is_empty() {
        return Err("nenhuma fixture carregada".to_owned());
    }
    if cfg.stop_after == StopAfter::Frames {
        return Ok(());
    }

    let bf_id = ModelId::new("blazeface-short-range", "v1").map_err(|e| e.to_string())?;
    let sf_id = ModelId::new("sface-2021dec", "2021dec").map_err(|e| e.to_string())?;
    let bf_desc = ModelDescriptor::new(
        bf_id.clone(),
        ModelTask::FaceDetection,
        cfg.bf_sha,
        BLAZEFACE_INPUT_SIZE,
        BLAZEFACE_INPUT_SIZE,
    )
    .map_err(|e| e.to_string())?;
    let sf_desc = ModelDescriptor::new(
        sf_id.clone(),
        ModelTask::FaceEmbedding,
        cfg.sf_sha,
        112,
        112,
    )
    .map_err(|e| e.to_string())?;

    if cfg.stop_after == StopAfter::LoadSfaceOnly {
        let (emb, _) = load_embedder(&cfg, sf_desc)?;
        black_box(&emb);
        if cfg.pause_ms > 0 {
            std::thread::sleep(Duration::from_millis(cfg.pause_ms));
        }
        return Ok(());
    }

    let (det, load_det_ms) = load_detector(&cfg, bf_desc)?;
    if cfg.stop_after == StopAfter::LoadBlazeface {
        black_box(det);
        return Ok(());
    }
    let (emb, load_emb_ms) = load_embedder(&cfg, sf_desc)?;
    let pair = combine_pair(det, emb)?;
    if cfg.stop_after == StopAfter::LoadSface {
        black_box(&pair);
        if cfg.pause_ms > 0 {
            std::thread::sleep(Duration::from_millis(cfg.pause_ms));
        }
        return Ok(());
    }

    if cfg.stop_after == StopAfter::FirstInfer {
        let rf = frames.first().ok_or("frame ausente")?;
        let frame = FrameRef::from_contiguous(
            rf.width,
            rf.height,
            PixelFormat::Rgb8,
            &rf.rgb,
            Rotation::Deg0,
            1,
        )
        .map_err(|e| e.to_string())?;
        let faces = pair.detect_with_kps(&frame)?;
        let face = faces.first().ok_or("nenhum rosto na 1a inferência")?;
        let aligned =
            align_face_112x112(&frame, &face.keypoints, &sf_id).map_err(|e| e.to_string())?;
        let emb_out = pair.infer_sf_aligned(&aligned)?;
        black_box(emb_out);
        return Ok(());
    }

    let CollectedFixtures {
        results: fixture_results,
        det_inputs,
        emb_inputs,
    } = collect_fixture_outputs(&pair, &frames, &bf_id, &sf_id)?;

    let pre_bf_stats = measure_stage(cfg.warmup, cfg.iterations, |i| {
        let rf = frames.get(i % frames.len()).ok_or("frame ausente")?;
        let frame = FrameRef::from_contiguous(
            rf.width,
            rf.height,
            PixelFormat::Rgb8,
            &rf.rgb,
            Rotation::Deg0,
            1,
        )
        .map_err(|e| e.to_string())?;
        let res = preprocess_letterbox_nchw(
            &frame,
            BLAZEFACE_INPUT_SIZE,
            BLAZEFACE_INPUT_SIZE,
            ChannelOrder::Rgb,
            Normalization::MinusOneToOne,
            &bf_id,
        )
        .map_err(|e| e.to_string())?;
        black_box(res);
        Ok(())
    })?;

    let align_stats = measure_stage(cfg.warmup, cfg.iterations, |i| {
        let idx = i % frames.len();
        let rf = frames.get(idx).ok_or("frame ausente")?;
        let fr = fixture_results.get(idx).ok_or("res ausente")?;
        let frame = FrameRef::from_contiguous(
            rf.width,
            rf.height,
            PixelFormat::Rgb8,
            &rf.rgb,
            Rotation::Deg0,
            1,
        )
        .map_err(|e| e.to_string())?;
        let res =
            align_face_112x112(&frame, &fr.face.keypoints, &sf_id).map_err(|e| e.to_string())?;
        black_box(res);
        Ok(())
    })?;

    let bf_infer_stats = measure_stage(cfg.warmup, cfg.iterations, |i| {
        let inp = det_inputs.get(i % det_inputs.len()).ok_or("inp ausente")?;
        let out = pair.infer_bf_raw(inp)?;
        black_box(out);
        Ok(())
    })?;

    let sf_infer_stats = measure_stage(cfg.warmup, cfg.iterations, |i| {
        let inp = emb_inputs.get(i % emb_inputs.len()).ok_or("inp ausente")?;
        let out = pair.infer_sf_aligned(inp)?;
        black_box(out);
        Ok(())
    })?;

    let e2e_stats = measure_stage(cfg.warmup, cfg.iterations, |i| {
        let rf = frames.get(i % frames.len()).ok_or("frame ausente")?;
        let frame = FrameRef::from_contiguous(
            rf.width,
            rf.height,
            PixelFormat::Rgb8,
            &rf.rgb,
            Rotation::Deg0,
            1,
        )
        .map_err(|e| e.to_string())?;
        let faces = pair.detect_with_kps(&frame)?;
        let face = faces.first().ok_or("nenhum rosto no e2e")?;
        let aligned =
            align_face_112x112(&frame, &face.keypoints, &sf_id).map_err(|e| e.to_string())?;
        let emb = pair.infer_sf_aligned(&aligned)?;
        black_box(emb);
        Ok(())
    })?;

    // Build synthetic sensor-oriented YUV frames (640x480, 1280x720, 1920x1080 upright -> Deg90, mirrored=true)
    let first_rf = frames.first().ok_or("frame ausente para YUV")?;
    let yuv_640 = build_sensor_yuv_canvas(first_rf, 640, 480, &bf_id)?;
    let yuv_720 = build_sensor_yuv_canvas(first_rf, 1280, 720, &bf_id)?;
    let yuv_1080 = build_sensor_yuv_canvas(first_rf, 1920, 1080, &bf_id)?;

    let kps_640 = detect_canvas_keypoints(&pair, &yuv_640, false)?;
    let kps_720 = detect_canvas_keypoints(&pair, &yuv_720, false)?;
    let kps_1080 = detect_canvas_keypoints(&pair, &yuv_1080, false)?;

    let mut scratch = FrameScratch::with_inference_capacity();
    let mut bf_scratch = BlazeFaceScratch::new();

    let fc_640_stats = measure_stage(cfg.warmup, cfg.iterations, |i| {
        let frame = yuv_640.as_frame(i % 2 == 1)?;
        let tf = preprocess_letterbox_nchw_into(
            &frame,
            BLAZEFACE_INPUT_SIZE,
            BLAZEFACE_INPUT_SIZE,
            ChannelOrder::Rgb,
            Normalization::MinusOneToOne,
            &bf_id,
            &mut scratch.detector_nchw,
        )
        .map_err(|e| e.to_string())?;
        align_face_112x112_into(
            &frame,
            &kps_640,
            ChannelOrder::Bgr,
            &sf_id,
            &mut scratch.align_nchw,
        )
        .map_err(|e| e.to_string())?;
        black_box((tf, &scratch.detector_nchw, &scratch.align_nchw));
        Ok(())
    })?;

    let fc_720_stats = measure_stage(cfg.warmup, cfg.iterations, |i| {
        let frame = yuv_720.as_frame(i % 2 == 1)?;
        let tf = preprocess_letterbox_nchw_into(
            &frame,
            BLAZEFACE_INPUT_SIZE,
            BLAZEFACE_INPUT_SIZE,
            ChannelOrder::Rgb,
            Normalization::MinusOneToOne,
            &bf_id,
            &mut scratch.detector_nchw,
        )
        .map_err(|e| e.to_string())?;
        align_face_112x112_into(
            &frame,
            &kps_720,
            ChannelOrder::Bgr,
            &sf_id,
            &mut scratch.align_nchw,
        )
        .map_err(|e| e.to_string())?;
        black_box((tf, &scratch.detector_nchw, &scratch.align_nchw));
        Ok(())
    })?;

    let fc_1080_stats = measure_stage(cfg.warmup, cfg.iterations, |i| {
        let frame = yuv_1080.as_frame(i % 2 == 1)?;
        let tf = preprocess_letterbox_nchw_into(
            &frame,
            BLAZEFACE_INPUT_SIZE,
            BLAZEFACE_INPUT_SIZE,
            ChannelOrder::Rgb,
            Normalization::MinusOneToOne,
            &bf_id,
            &mut scratch.detector_nchw,
        )
        .map_err(|e| e.to_string())?;
        align_face_112x112_into(
            &frame,
            &kps_1080,
            ChannelOrder::Bgr,
            &sf_id,
            &mut scratch.align_nchw,
        )
        .map_err(|e| e.to_string())?;
        black_box((tf, &scratch.detector_nchw, &scratch.align_nchw));
        Ok(())
    })?;

    let e2e_yuv_stats = measure_stage(cfg.warmup, cfg.iterations, |i| {
        let frame = yuv_720.as_frame(i % 2 == 1)?;
        let faces = pair.detect_with_kps_scratch(&frame, &mut scratch, &mut bf_scratch)?;
        let face = faces.first().ok_or("nenhum rosto no e2e yuv")?;
        let emb = pair.embed_with_kps_scratch(&frame, &face.keypoints, &mut scratch)?;
        black_box(emb);
        Ok(())
    })?;

    // Optional strategy (a) vs (b) and prefilter comparison only when requested via env
    // so regular `perf` runs stay fast.
    if std::env::var_os("VULTUS_YUV_COMPARE").is_some() {
        let mut report_str = String::new();
        for (label, canvas, kps) in [
            ("640x480", &yuv_640, &kps_640),
            ("1280x720", &yuv_720, &kps_720),
            ("1920x1080", &yuv_1080, &kps_1080),
        ] {
            let strat_a = measure_stage(cfg.warmup, 100, |i| {
                let frame = canvas.as_frame(i % 2 == 1)?;
                let (uw, uh) = convert_frame_to_rgb_into(&frame, &mut scratch.rgb_u8, &bf_id)
                    .map_err(|e| e.to_string())?;
                let upright = FrameRef::from_contiguous(
                    uw,
                    uh,
                    PixelFormat::Rgb8,
                    &scratch.rgb_u8,
                    Rotation::Deg0,
                    1,
                )
                .map_err(|e| e.to_string())?;
                let tf = preprocess_letterbox_nchw_into(
                    &upright,
                    BLAZEFACE_INPUT_SIZE,
                    BLAZEFACE_INPUT_SIZE,
                    ChannelOrder::Rgb,
                    Normalization::MinusOneToOne,
                    &bf_id,
                    &mut scratch.detector_nchw,
                )
                .map_err(|e| e.to_string())?;
                align_face_112x112_into(
                    &upright,
                    kps,
                    ChannelOrder::Bgr,
                    &sf_id,
                    &mut scratch.align_nchw,
                )
                .map_err(|e| e.to_string())?;
                black_box(tf);
                Ok(())
            })?;
            let strat_b_noprefilter = measure_stage(cfg.warmup, 100, |i| {
                let frame = canvas.as_frame(i % 2 == 1)?;
                let tf = preprocess_letterbox_nchw_with_filter(
                    &frame,
                    BLAZEFACE_INPUT_SIZE,
                    BLAZEFACE_INPUT_SIZE,
                    ChannelOrder::Rgb,
                    Normalization::MinusOneToOne,
                    false,
                    &bf_id,
                    &mut scratch.detector_nchw,
                )
                .map_err(|e| e.to_string())?;
                align_face_112x112_into(
                    &frame,
                    kps,
                    ChannelOrder::Bgr,
                    &sf_id,
                    &mut scratch.align_nchw,
                )
                .map_err(|e| e.to_string())?;
                black_box(tf);
                Ok(())
            })?;
            let _ = writeln!(
                report_str,
                "{label}: strat_a(p50={:.3}ms, p95={:.3}ms) strat_b_noprefilter(p50={:.3}ms, p95={:.3}ms)",
                strat_a.p50 / 1000.0,
                strat_a.p95 / 1000.0,
                strat_b_noprefilter.p50 / 1000.0,
                strat_b_noprefilter.p95 / 1000.0
            );
        }
        let _ = fs::write("/tmp/vultus_yuv_compare.txt", report_str);
    }

    let json = serialize_worker_json(
        &cfg,
        load_det_ms,
        load_emb_ms,
        &pre_bf_stats,
        &align_stats,
        &bf_infer_stats,
        &sf_infer_stats,
        &e2e_stats,
        &fc_640_stats,
        &fc_720_stats,
        &fc_1080_stats,
        &e2e_yuv_stats,
        &fixture_results,
    );
    fs::write(&cfg.out_path, json)
        .map_err(|e| format!("falha ao gravar {}: {e}", cfg.out_path.display()))?;
    Ok(())
}

fn measure_stage<F>(warmup: usize, iterations: usize, mut op: F) -> Result<SummaryStats, String>
where
    F: FnMut(usize) -> Result<(), String>,
{
    for i in 0..warmup {
        op(i)?;
    }
    let mut samples_us = Vec::with_capacity(iterations);
    for i in 0..iterations {
        let start = Instant::now();
        op(i)?;
        let dur: Duration = start.elapsed();
        samples_us.push(dur.as_secs_f64() * 1_000_000.0);
    }
    Ok(compute_stats(&mut samples_us))
}

fn compute_stats(samples: &mut [f64]) -> SummaryStats {
    samples.sort_by(f64::total_cmp);
    let len = samples.len();
    let sum: f64 = samples.iter().sum();
    let mean = if len > 0 {
        sum / u64_to_f64(len as u64)
    } else {
        0.0
    };
    SummaryStats {
        p50: percentile_sorted(samples, 0.50),
        p95: percentile_sorted(samples, 0.95),
        p99: percentile_sorted(samples, 0.99),
        mean,
    }
}

fn percentile_sorted(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let max_idx = sorted.len() - 1;
    let raw = u64_to_f64(max_idx as u64) * p;
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let idx = (raw.round() as usize).min(max_idx);
    sorted.get(idx).copied().unwrap_or(0.0)
}

#[allow(clippy::cast_precision_loss)]
fn u64_to_f64(v: u64) -> f64 {
    v as f64
}

#[allow(clippy::too_many_arguments)]
fn serialize_worker_json(
    cfg: &Config,
    load_det_ms: f64,
    load_emb_ms: f64,
    pre_bf: &SummaryStats,
    align: &SummaryStats,
    bf_infer: &SummaryStats,
    sf_infer: &SummaryStats,
    e2e: &SummaryStats,
    fc_640: &SummaryStats,
    fc_720: &SummaryStats,
    fc_1080: &SummaryStats,
    e2e_yuv: &SummaryStats,
    fixtures: &[FixtureResult],
) -> String {
    let mut out = String::with_capacity(32 * 1024);
    let _ = writeln!(out, "{{");
    let _ = writeln!(out, "  \"runtime\": \"{}\",", cfg.runtime);
    let _ = writeln!(out, "  \"thread_mode\": \"{}\",", cfg.threads.as_label());
    let _ = writeln!(out, "  \"warmup\": {},", cfg.warmup);
    let _ = writeln!(out, "  \"iterations\": {},", cfg.iterations);
    let _ = writeln!(out, "  \"cold_load_blazeface_ms\": {load_det_ms:.4},");
    let _ = writeln!(out, "  \"cold_load_sface_ms\": {load_emb_ms:.4},");
    write_stats_field(&mut out, "preprocess_blazeface_us", pre_bf, true);
    write_stats_field(&mut out, "align_umeyama_112_us", align, true);
    write_stats_field(&mut out, "blazeface_infer_us", bf_infer, true);
    write_stats_field(&mut out, "sface_infer_us", sf_infer, true);
    write_stats_field(&mut out, "e2e_detect_align_embed_us", e2e, true);
    write_stats_field(&mut out, "frame_convert_us", fc_720, true);
    write_stats_field(&mut out, "frame_convert_640x480_us", fc_640, true);
    write_stats_field(&mut out, "frame_convert_1920x1080_us", fc_1080, true);
    write_stats_field(&mut out, "e2e_detect_align_embed_yuv_us", e2e_yuv, true);
    let _ = writeln!(out, "  \"fixtures\": [");
    for (idx, fx) in fixtures.iter().enumerate() {
        let comma = if idx + 1 < fixtures.len() { "," } else { "" };
        let b = fx.face.detection.bbox();
        let _ = writeln!(out, "    {{");
        let _ = writeln!(out, "      \"file\": \"{}\",", fx.name);
        let _ = writeln!(
            out,
            "      \"bbox\": [{:.6}, {:.6}, {:.6}, {:.6}],",
            b.x(),
            b.y(),
            b.width(),
            b.height()
        );
        let _ = writeln!(
            out,
            "      \"confidence\": {:.6},",
            fx.face.detection.confidence().value()
        );
        let _ = write!(out, "      \"keypoints\": [");
        for (k, kp) in fx.face.keypoints.iter().enumerate() {
            let sep = if k + 1 < fx.face.keypoints.len() {
                ", "
            } else {
                ""
            };
            let _ = write!(out, "[{:.6}, {:.6}]{sep}", kp.x, kp.y);
        }
        let _ = writeln!(out, "],");
        let _ = write!(out, "      \"embedding\": [");
        for (e_idx, &val) in fx.embedding.iter().enumerate() {
            let sep = if e_idx + 1 < fx.embedding.len() {
                ", "
            } else {
                ""
            };
            let _ = write!(out, "{val:.8}{sep}");
        }
        let _ = writeln!(out, "]");
        let _ = writeln!(out, "    }}{comma}");
    }
    let _ = writeln!(out, "  ]");
    let _ = writeln!(out, "}}");
    out
}

fn write_stats_field(out: &mut String, name: &str, s: &SummaryStats, trailing_comma: bool) {
    let comma = if trailing_comma { "," } else { "" };
    let _ = writeln!(
        out,
        "  \"{name}\": {{\"p50\": {:.3}, \"p95\": {:.3}, \"p99\": {:.3}, \"mean\": {:.3}}}{comma}",
        s.p50, s.p95, s.p99, s.mean
    );
}

fn load_raw_frames(dir: &Path, names: &[String]) -> Result<Vec<RawFrame>, String> {
    let mut frames = Vec::with_capacity(names.len());
    for name in names {
        let bytes = fs::read(dir.join(format!("{name}.rgb")))
            .map_err(|e| format!("falha ao ler frame raw {name}: {e}"))?;
        let header = bytes.get(..8).ok_or("frame raw curto")?;
        let w = u32::from_le_bytes([
            *header.first().ok_or("w")?,
            *header.get(1).ok_or("w")?,
            *header.get(2).ok_or("w")?,
            *header.get(3).ok_or("w")?,
        ]);
        let h = u32::from_le_bytes([
            *header.get(4).ok_or("h")?,
            *header.get(5).ok_or("h")?,
            *header.get(6).ok_or("h")?,
            *header.get(7).ok_or("h")?,
        ]);
        let rgb = bytes.get(8..).ok_or("payload curto")?.to_vec();
        frames.push(RawFrame {
            name: name.clone(),
            width: w,
            height: h,
            rgb,
        });
    }
    Ok(frames)
}

fn parse_args() -> Result<Config, String> {
    let mut args = std::env::args().skip(1);
    let mut runtime = None;
    let mut threads = None;
    let mut bf_path = None;
    let mut bf_sha = None;
    let mut sf_path = None;
    let mut sf_sha = None;
    let mut dylib_path = None;
    let mut frames_dir = None;
    let mut frame_names = Vec::new();
    let mut warmup = 20_usize;
    let mut iterations = 200_usize;
    let mut out_path = None;
    let mut stop_after = StopAfter::Steady;
    let mut pause_ms = 0_u64;

    while let Some(arg) = args.next() {
        let next_val =
            |args: &mut std::iter::Skip<std::env::Args>, flag: &str| -> Result<String, String> {
                args.next()
                    .ok_or_else(|| format!("falta valor para {flag}"))
            };
        match arg.as_str() {
            "--runtime" => runtime = Some(next_val(&mut args, "--runtime")?),
            "--threads" => {
                let v = next_val(&mut args, "--threads")?;
                threads = Some(match v.as_str() {
                    "1" => ThreadConfig::SingleThread,
                    "default" => ThreadConfig::Default,
                    _ => return Err(format!("--threads inválido: {v}")),
                });
            }
            "--blazeface" => bf_path = Some(PathBuf::from(next_val(&mut args, "--blazeface")?)),
            "--bf-sha" => bf_sha = Some(parse_sha(&next_val(&mut args, "--bf-sha")?)?),
            "--sface" => sf_path = Some(PathBuf::from(next_val(&mut args, "--sface")?)),
            "--sf-sha" => sf_sha = Some(parse_sha(&next_val(&mut args, "--sf-sha")?)?),
            "--dylib" => dylib_path = Some(PathBuf::from(next_val(&mut args, "--dylib")?)),
            "--frames-dir" => {
                frames_dir = Some(PathBuf::from(next_val(&mut args, "--frames-dir")?));
            }
            "--frames" => {
                let raw = next_val(&mut args, "--frames")?;
                frame_names = raw.split(',').map(str::to_owned).collect();
            }
            "--warmup" => {
                warmup = next_val(&mut args, "--warmup")?
                    .parse()
                    .map_err(|_| "warmup inválido".to_owned())?;
            }
            "--iterations" => {
                iterations = next_val(&mut args, "--iterations")?
                    .parse()
                    .map_err(|_| "iterations inválido".to_owned())?;
            }
            "--out" => out_path = Some(PathBuf::from(next_val(&mut args, "--out")?)),
            "--stop-after" => stop_after = StopAfter::parse(&next_val(&mut args, "--stop-after")?)?,
            "--pause-ms" => {
                pause_ms = next_val(&mut args, "--pause-ms")?
                    .parse()
                    .map_err(|_| "pause-ms inválido".to_owned())?;
            }
            other => return Err(format!("flag desconhecida: {other}")),
        }
    }

    Ok(Config {
        runtime: runtime.ok_or("--runtime obrigatório")?,
        threads: threads.ok_or("--threads obrigatório")?,
        bf_path: bf_path.ok_or("--blazeface obrigatório")?,
        bf_sha: bf_sha.ok_or("--bf-sha obrigatório")?,
        sf_path: sf_path.ok_or("--sface obrigatório")?,
        sf_sha: sf_sha.ok_or("--sf-sha obrigatório")?,
        dylib_path: dylib_path.ok_or("--dylib obrigatório")?,
        frames_dir: frames_dir.ok_or("--frames-dir obrigatório")?,
        frame_names,
        warmup,
        iterations,
        out_path: out_path.ok_or("--out obrigatório")?,
        stop_after,
        pause_ms,
    })
}

fn parse_sha(hex: &str) -> Result<[u8; 32], String> {
    if hex.len() != 64 {
        return Err("sha256 deve ter 64 hex".to_owned());
    }
    let mut out = [0_u8; 32];
    let (chunks, _) = hex.as_bytes().as_chunks::<2>();
    for (i, pair) in chunks.iter().enumerate() {
        let s = std::str::from_utf8(pair).map_err(|e| e.to_string())?;
        let byte = u8::from_str_radix(s, 16).map_err(|e| e.to_string())?;
        if let Some(slot) = out.get_mut(i) {
            *slot = byte;
        }
    }
    Ok(out)
}

struct SensorYuvCanvas {
    sw: u32,
    sh: u32,
    y_stride: usize,
    uv_stride: usize,
    y: Vec<u8>,
    uv: Vec<u8>,
}

impl SensorYuvCanvas {
    fn as_frame(&self, use_yuv420_888: bool) -> Result<FrameRef<'_>, String> {
        let planes = if use_yuv420_888 {
            let cw = self.sw as usize / 2;
            let ch = self.sh as usize / 2;
            let v_end = (ch - 1) * self.uv_stride + (cw - 1) * 2 + 1;
            let u_end = 1 + v_end;
            let u_slice = self.uv.get(1..u_end).ok_or("uv slice curta (u)")?;
            let v_slice = self.uv.get(..v_end).ok_or("uv slice curta (v)")?;
            FramePlanes::Yuv420 {
                y: &self.y,
                y_stride: self.y_stride,
                u: u_slice,
                u_stride: self.uv_stride,
                u_pixel_stride: 2,
                v: v_slice,
                v_stride: self.uv_stride,
                v_pixel_stride: 2,
            }
        } else {
            FramePlanes::SemiPlanar {
                y: &self.y,
                y_stride: self.y_stride,
                uv: &self.uv,
                uv_stride: self.uv_stride,
            }
        };
        let fmt = if use_yuv420_888 {
            PixelFormat::Yuv420888
        } else {
            PixelFormat::Nv21
        };
        FrameRef::from_planes(self.sw, self.sh, fmt, planes, Rotation::Deg90, 1)
            .map(|f| f.with_mirrored(true).with_yuv_range(YuvRange::Full))
            .map_err(|e| e.to_string())
    }
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss
)]
fn build_sensor_yuv_canvas(
    src: &RawFrame,
    uw: u32,
    uh: u32,
    model_id: &ModelId,
) -> Result<SensorYuvCanvas, String> {
    // Render upright canvas (uw x uh) with src face centered and scaled to ~75% height.
    let mut upright = vec![36_u8; (uw as usize) * (uh as usize) * 3];
    let scale = (uh as f32 * 0.75) / (src.height as f32);
    let fw = ((src.width as f32 * scale).round() as u32).clamp(2, uw);
    let fh = ((src.height as f32 * scale).round() as u32).clamp(2, uh);
    let ox = (uw - fw) / 2;
    let oy = (uh - fh) / 2;

    for dy in 0..fh {
        let sy = ((dy as f32 + 0.5) / (fh as f32) * (src.height as f32))
            .floor()
            .clamp(0.0, (src.height - 1) as f32) as usize;
        for dx in 0..fw {
            let sx = ((dx as f32 + 0.5) / (fw as f32) * (src.width as f32))
                .floor()
                .clamp(0.0, (src.width - 1) as f32) as usize;
            let si = (sy * src.width as usize + sx) * 3;
            let di = ((oy + dy) as usize * uw as usize + (ox + dx) as usize) * 3;
            if let (Some(dst), Some(s_px)) = (upright.get_mut(di..di + 3), src.rgb.get(si..si + 3))
            {
                dst.copy_from_slice(s_px);
            }
        }
    }

    // Rotate & mirror upright -> sensor (Deg90, mirrored=true -> sw=uh, sh=uw)
    let (sw, sh) = (uh, uw);
    let tf = OrientationTransform::new(
        sw,
        sh,
        vultus_core::frame::FrameOrientation::new(Rotation::Deg90, true),
        model_id,
    )
    .map_err(|e| e.to_string())?;
    let mut sensor_rgb = vec![0_u8; (sw as usize) * (sh as usize) * 3];
    for uy in 0..uh as usize {
        for ux in 0..uw as usize {
            let (sx, sy) = tf.upright_px_to_sensor_px(ux, uy);
            let si = (uy * uw as usize + ux) * 3;
            let di = (sy * sw as usize + sx) * 3;
            if let (Some(dst), Some(s_px)) =
                (sensor_rgb.get_mut(di..di + 3), upright.get(si..si + 3))
            {
                dst.copy_from_slice(s_px);
            }
        }
    }

    let y_stride = sw as usize + 64;
    let uv_stride = sw as usize + 64;
    let mut y_plane = vec![0x5A_u8; sh as usize * y_stride];
    let mut uv_plane = vec![0x7E_u8; (sh as usize / 2) * uv_stride];

    for sy in 0..sh as usize {
        for sx in 0..sw as usize {
            let i = (sy * sw as usize + sx) * 3;
            let r = f32::from(sensor_rgb.get(i).copied().unwrap_or(0));
            let g = f32::from(sensor_rgb.get(i + 1).copied().unwrap_or(0));
            let b = f32::from(sensor_rgb.get(i + 2).copied().unwrap_or(0));
            let luma = (0.299 * r + 0.587 * g + 0.114 * b)
                .round()
                .clamp(0.0, 255.0) as u8;
            if let Some(slot) = y_plane.get_mut(sy * y_stride + sx) {
                *slot = luma;
            }
        }
    }

    for cy in 0..(sh as usize / 2) {
        for cx in 0..(sw as usize / 2) {
            let i = ((cy * 2) * sw as usize + (cx * 2)) * 3;
            let r = f32::from(sensor_rgb.get(i).copied().unwrap_or(0));
            let g = f32::from(sensor_rgb.get(i + 1).copied().unwrap_or(0));
            let b = f32::from(sensor_rgb.get(i + 2).copied().unwrap_or(0));
            let u_val = (-0.168_736 * r - 0.331_264 * g + 0.5 * b + 128.0)
                .round()
                .clamp(0.0, 255.0) as u8;
            let v_val = (0.5 * r - 0.418_688 * g - 0.081_312 * b + 128.0)
                .round()
                .clamp(0.0, 255.0) as u8;
            let idx = cy * uv_stride + cx * 2;
            if let Some(slot) = uv_plane.get_mut(idx) {
                *slot = v_val;
            }
            if let Some(slot) = uv_plane.get_mut(idx + 1) {
                *slot = u_val;
            }
        }
    }

    Ok(SensorYuvCanvas {
        sw,
        sh,
        y_stride,
        uv_stride,
        y: y_plane,
        uv: uv_plane,
    })
}

fn detect_canvas_keypoints(
    pair: &RuntimePair,
    canvas: &SensorYuvCanvas,
    use_yuv420_888: bool,
) -> Result<[Point2f; 6], String> {
    let frame = canvas.as_frame(use_yuv420_888)?;
    let faces = pair.detect_with_kps(&frame)?;
    let face = faces
        .first()
        .ok_or("nenhum rosto detectado no canvas YUV")?;
    Ok(face.keypoints)
}
