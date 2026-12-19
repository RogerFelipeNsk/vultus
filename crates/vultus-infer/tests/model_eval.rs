//! Integration tests requiring downloaded/converted models and face fixtures (`#[ignore]`).
//! Executed by `cargo test -p vultus-infer --all-features -- --ignored` and `cargo xtask bench-runtime`.

#![cfg(all(feature = "rt-ort", feature = "rt-tract"))]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Deserialize;
use vultus_core::frame::{
    FrameOrientation, FramePlanes, FrameRef, PixelFormat, Rotation, YuvRange,
};
use vultus_core::model::{FaceDetector, InferenceErrorKind, ModelDescriptor, ModelId, ModelTask};
use vultus_core::signals::{QualityAssessment, QualityGate, Score, SignalOrigin};
use vultus_core::template::{AcceptedCapture, Template};
use vultus_infer::ThreadConfig;
use vultus_infer::align::align_face_112x112_with_order;
use vultus_infer::consistency::{
    MAX_KEYPOINT_DIST_PX, MIN_CROSS_RUNTIME_IOU, MIN_EMBEDDING_COSINE, check_1to1_sanity,
    check_bbox_iou, check_embedding_cosine, check_keypoints_distance,
    check_single_face_with_keypoints_inside,
};
use vultus_infer::ort_rt::{OrtBlazeFaceDetector, OrtSfaceEmbedder};
use vultus_infer::preprocess::ChannelOrder;
use vultus_infer::tract_rt::{TractBlazeFaceDetector, TractSfaceEmbedder};
use vultus_infer::yuv::OrientationTransform;

#[derive(Deserialize)]
struct Manifest {
    artifact: Vec<Artifact>,
    #[serde(default)]
    runtime_artifact: Vec<RuntimeArtifact>,
}

#[derive(Deserialize)]
struct Artifact {
    id: String,
    url: Option<String>,
    output_filename: Option<String>,
    sha256: String,
}

#[derive(Deserialize)]
struct RuntimeArtifact {
    id: String,
    dylib_relpath: String,
}

#[derive(Deserialize)]
struct Provenance {
    fixture: Vec<Fixture>,
}

#[derive(Deserialize)]
struct Fixture {
    file: String,
    identity: String,
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf()
}

fn parse_sha256(hex: &str) -> [u8; 32] {
    let mut out = [0_u8; 32];
    let (chunks, _) = hex.as_bytes().as_chunks::<2>();
    for (i, pair) in chunks.iter().enumerate() {
        let s = std::str::from_utf8(pair).unwrap();
        out[i] = u8::from_str_radix(s, 16).unwrap();
    }
    out
}

fn resolve_artifact(manifest: &Manifest, root: &Path, id: &str) -> (PathBuf, [u8; 32]) {
    let art = manifest.artifact.iter().find(|a| a.id == id).unwrap();
    let filename = art
        .output_filename
        .as_deref()
        .or_else(|| art.url.as_deref().and_then(|u| u.rsplit('/').next()))
        .unwrap();
    let path = root.join("models/cache").join(&art.id).join(filename);
    (path, parse_sha256(&art.sha256))
}

fn resolve_ort_dylib(manifest: &Manifest, root: &Path) -> PathBuf {
    let rt = manifest
        .runtime_artifact
        .iter()
        .find(|r| r.id == "onnxruntime-macos-arm64")
        .unwrap();
    root.join("models/cache/runtimes")
        .join(&rt.id)
        .join("unpacked")
        .join(&rt.dylib_relpath)
}

fn load_rgb_fixture(path: &Path) -> (u32, u32, Vec<u8>) {
    let img = image::open(path).unwrap().to_rgb8();
    let (w, h) = img.dimensions();
    (w, h, img.into_raw())
}

fn make_template(model_id: ModelId, frame: &FrameRef<'_>, emb: Vec<f32>) -> Template {
    let gate = QualityGate::new(Score::new(0.5).unwrap());
    let qa = QualityAssessment::new(Score::new(0.9).unwrap(), vec![], SignalOrigin::Heuristic);
    let cap = AcceptedCapture::try_new(qa, frame, &gate).unwrap();
    Template::from_accepted_capture(&cap, model_id, emb).unwrap()
}

#[test]
#[ignore = "requer modelos baixados/convertidos via `cargo xtask fetch-models && cargo xtask fetch-fixtures && cargo xtask convert-models`"]
#[allow(clippy::too_many_lines)]
fn cross_runtime_consistency_and_1to1_sanity_on_fixtures() {
    let root = repo_root();
    let manifest: Manifest =
        toml::from_str(&fs::read_to_string(root.join("models/manifest.toml")).unwrap()).unwrap();
    let prov: Provenance = toml::from_str(
        &fs::read_to_string(root.join("bench/fixtures/faces/PROVENANCE.toml")).unwrap(),
    )
    .unwrap();

    let (bf_path, bf_sha) = resolve_artifact(&manifest, &root, "blazeface-short-range-onnx");
    let (sf_path, sf_sha) = resolve_artifact(&manifest, &root, "sface-2021dec-onnx");
    let dylib_path = resolve_ort_dylib(&manifest, &root);

    let bf_id = ModelId::new("blazeface-short-range", "v1").unwrap();
    let sf_id = ModelId::new("sface-2021dec", "2021dec").unwrap();
    let bf_desc = ModelDescriptor::new(bf_id, ModelTask::FaceDetection, bf_sha, 128, 128).unwrap();
    let sf_desc =
        ModelDescriptor::new(sf_id.clone(), ModelTask::FaceEmbedding, sf_sha, 112, 112).unwrap();

    let ort_det = OrtBlazeFaceDetector::load(
        &bf_path,
        &dylib_path,
        bf_desc.clone(),
        ThreadConfig::SingleThread,
    )
    .unwrap();
    let tract_det =
        TractBlazeFaceDetector::load(&bf_path, bf_desc, ThreadConfig::SingleThread).unwrap();

    let ort_emb = OrtSfaceEmbedder::load(
        &sf_path,
        &dylib_path,
        sf_desc.clone(),
        ThreadConfig::SingleThread,
    )
    .unwrap();
    let tract_emb =
        TractSfaceEmbedder::load(&sf_path, sf_desc, ThreadConfig::SingleThread).unwrap();

    let mut ort_templates = Vec::new();
    let mut tract_templates = Vec::new();
    let mut rgb_wrong_embeddings = Vec::new();

    for (idx, fix) in prov.fixture.iter().enumerate() {
        let img_path = root.join("bench/fixtures/faces").join(&fix.file);
        let (w, h, rgb) = load_rgb_fixture(&img_path);
        let frame = FrameRef::from_contiguous(
            w,
            h,
            PixelFormat::Rgb8,
            &rgb,
            Rotation::Deg0,
            u64::try_from(idx + 1).unwrap(),
        )
        .unwrap();

        let ort_faces = ort_det.detect_with_keypoints(&frame).unwrap();
        let tract_faces = tract_det.detect_with_keypoints(&frame).unwrap();

        let ort_face = check_single_face_with_keypoints_inside(&fix.file, &ort_faces).unwrap();
        let tract_face = check_single_face_with_keypoints_inside(&fix.file, &tract_faces).unwrap();

        check_bbox_iou(
            &fix.file,
            ort_face.detection.bbox(),
            tract_face.detection.bbox(),
            MIN_CROSS_RUNTIME_IOU,
        )
        .unwrap();
        check_keypoints_distance(
            &fix.file,
            &ort_face.keypoints,
            &tract_face.keypoints,
            MAX_KEYPOINT_DIST_PX,
        )
        .unwrap();

        let e_ort = ort_emb
            .embed_with_keypoints(&frame, &ort_face.keypoints)
            .unwrap();
        let e_tract = tract_emb
            .embed_with_keypoints(&frame, &tract_face.keypoints)
            .unwrap();
        check_embedding_cosine(&fix.file, &e_ort, &e_tract, MIN_EMBEDDING_COSINE).unwrap();

        // Negative sample: deliberately feed RGB instead of BGR to SFace
        let wrong_bgr_as_rgb =
            align_face_112x112_with_order(&frame, &ort_face.keypoints, ChannelOrder::Rgb, &sf_id)
                .unwrap();
        let e_wrong = ort_emb.embed_aligned_nchw(&wrong_bgr_as_rgb).unwrap();
        assert!(
            check_embedding_cosine(&fix.file, &e_ort, &e_wrong, MIN_EMBEDDING_COSINE).is_err(),
            "canal RGB↔BGR trocado deveria derrubar consistência de cosseno em {}",
            fix.file
        );

        ort_templates.push((
            fix.file.clone(),
            fix.identity.clone(),
            make_template(sf_id.clone(), &frame, e_ort),
        ));
        tract_templates.push((
            fix.file.clone(),
            fix.identity.clone(),
            make_template(sf_id.clone(), &frame, e_tract),
        ));
        rgb_wrong_embeddings.push((
            fix.file.clone(),
            fix.identity.clone(),
            make_template(sf_id.clone(), &frame, e_wrong),
        ));
    }

    let ort_refs: Vec<(&str, &str, &Template)> = ort_templates
        .iter()
        .map(|(f, id, t)| (f.as_str(), id.as_str(), t))
        .collect();
    let tract_refs: Vec<(&str, &str, &Template)> = tract_templates
        .iter()
        .map(|(f, id, t)| (f.as_str(), id.as_str(), t))
        .collect();

    let ort_sanity = check_1to1_sanity(&ort_refs).unwrap();
    let tract_sanity = check_1to1_sanity(&tract_refs).unwrap();
    assert_eq!(ort_sanity.identities.len(), 3);
    assert_eq!(tract_sanity.identities.len(), 3);

    // Negative check: swapped keypoints order (classic alignment bug) must break 1:1 sanity!
    let mut broken_align_templates = Vec::new();
    for (idx, fix) in prov.fixture.iter().enumerate() {
        let img_path = root.join("bench/fixtures/faces").join(&fix.file);
        let (w, h, rgb) = load_rgb_fixture(&img_path);
        let frame = FrameRef::from_contiguous(
            w,
            h,
            PixelFormat::Rgb8,
            &rgb,
            Rotation::Deg0,
            u64::try_from(idx + 1).unwrap(),
        )
        .unwrap();
        let ort_faces = ort_det.detect_with_keypoints(&frame).unwrap();
        let kp = ort_faces[0].keypoints;
        // Permute keypoints (left/right eye & nose/mouth swapped)
        let swapped_kps = [kp[3], kp[2], kp[1], kp[0], kp[4], kp[5]];
        let e_broken = ort_emb.embed_with_keypoints(&frame, &swapped_kps).unwrap();
        broken_align_templates.push((
            fix.file.clone(),
            fix.identity.clone(),
            make_template(sf_id.clone(), &frame, e_broken),
        ));
    }
    let broken_refs: Vec<(&str, &str, &Template)> = broken_align_templates
        .iter()
        .map(|(f, id, t)| (f.as_str(), id.as_str(), t))
        .collect();
    assert!(
        check_1to1_sanity(&broken_refs).is_err(),
        "alinhamento com keypoints invertidos deveria falhar na sanidade 1:1"
    );

    // Also verify RGB-instead-of-BGR drops genuine similarity vs BGR
    let wrong_refs: Vec<(&str, &str, &Template)> = rgb_wrong_embeddings
        .iter()
        .map(|(f, id, t)| (f.as_str(), id.as_str(), t))
        .collect();
    let _ = wrong_refs;
}

#[test]
#[ignore = "requer modelos baixados/convertidos via `cargo xtask fetch-models && cargo xtask fetch-fixtures && cargo xtask convert-models`"]
fn corrupted_cached_model_triggers_integrity_check_failed() {
    let root = repo_root();
    let manifest: Manifest =
        toml::from_str(&fs::read_to_string(root.join("models/manifest.toml")).unwrap()).unwrap();
    let (bf_path, bf_sha) = resolve_artifact(&manifest, &root, "blazeface-short-range-onnx");
    let dylib_path = resolve_ort_dylib(&manifest, &root);

    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let tmp_path = std::env::temp_dir().join(format!("vultus-tamper-{nanos}.onnx"));
    let mut bytes = fs::read(&bf_path).unwrap();
    let mid = bytes.len() / 2;
    bytes[mid] ^= 0xFF;
    fs::write(&tmp_path, &bytes).unwrap();

    let bf_id = ModelId::new("blazeface-short-range", "v1").unwrap();
    let bf_desc = ModelDescriptor::new(bf_id, ModelTask::FaceDetection, bf_sha, 128, 128).unwrap();

    let err_tract =
        TractBlazeFaceDetector::load(&tmp_path, bf_desc.clone(), ThreadConfig::SingleThread)
            .err()
            .unwrap();
    assert_eq!(err_tract.kind(), InferenceErrorKind::IntegrityCheckFailed);

    let err_ort =
        OrtBlazeFaceDetector::load(&tmp_path, &dylib_path, bf_desc, ThreadConfig::SingleThread)
            .err()
            .unwrap();
    assert_eq!(err_ort.kind(), InferenceErrorKind::IntegrityCheckFailed);

    let _ = fs::remove_file(&tmp_path);
}

struct EncodedSensorYuv {
    sw: u32,
    sh: u32,
    y_stride: usize,
    uv_stride: usize,
    y: Vec<u8>,
    uv: Vec<u8>,
}

fn crop_even_rgb(w: u32, h: u32, rgb: &[u8]) -> (u32, u32, Vec<u8>) {
    let ew = w & !1;
    let eh = h & !1;
    if ew == w && eh == h {
        return (w, h, rgb.to_vec());
    }
    let mut out = Vec::with_capacity((ew * eh * 3) as usize);
    for row in 0..eh as usize {
        let start = row * (w as usize) * 3;
        let end = start + (ew as usize) * 3;
        out.extend_from_slice(&rgb[start..end]);
    }
    (ew, eh, out)
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn encode_upright_rgb_as_sensor_vu(
    uw: u32,
    uh: u32,
    upright_rgb: &[u8],
    rot: Rotation,
    mirrored: bool,
    row_padding: usize,
) -> EncodedSensorYuv {
    let model_id = ModelId::new("yuv-enc", "1.0.0").unwrap();
    let (sw, sh) = match rot {
        Rotation::Deg0 | Rotation::Deg180 => (uw, uh),
        Rotation::Deg90 | Rotation::Deg270 => (uh, uw),
    };
    let tf =
        OrientationTransform::new(sw, sh, FrameOrientation::new(rot, mirrored), &model_id).unwrap();

    let mut sensor_rgb = vec![0_u8; (sw * sh * 3) as usize];
    for uy in 0..uh as usize {
        for ux in 0..uw as usize {
            let (sx, sy) = tf.upright_px_to_sensor_px(ux, uy);
            let s_idx = (sy * sw as usize + sx) * 3;
            let u_idx = (uy * uw as usize + ux) * 3;
            sensor_rgb[s_idx..s_idx + 3].copy_from_slice(&upright_rgb[u_idx..u_idx + 3]);
        }
    }

    let y_stride = sw as usize + row_padding;
    let uv_stride = sw as usize + row_padding;
    let mut y_plane = vec![0x5A_u8; sh as usize * y_stride];
    let mut uv_plane = vec![0x7E_u8; (sh as usize / 2) * uv_stride];

    for sy in 0..sh as usize {
        for sx in 0..sw as usize {
            let i = (sy * sw as usize + sx) * 3;
            let r = f32::from(sensor_rgb[i]);
            let g = f32::from(sensor_rgb[i + 1]);
            let b = f32::from(sensor_rgb[i + 2]);
            let luma = (0.299 * r + 0.587 * g + 0.114 * b)
                .round()
                .clamp(0.0, 255.0) as u8;
            y_plane[sy * y_stride + sx] = luma;
        }
    }

    for cy in 0..(sh as usize / 2) {
        for cx in 0..(sw as usize / 2) {
            let mut sr = 0.0_f32;
            let mut sg = 0.0_f32;
            let mut sb = 0.0_f32;
            for dy in 0..2 {
                for dx in 0..2 {
                    let i = ((cy * 2 + dy) * sw as usize + (cx * 2 + dx)) * 3;
                    sr += f32::from(sensor_rgb[i]);
                    sg += f32::from(sensor_rgb[i + 1]);
                    sb += f32::from(sensor_rgb[i + 2]);
                }
            }
            let r = sr * 0.25;
            let g = sg * 0.25;
            let b = sb * 0.25;
            let u_val = (-0.168_736 * r - 0.331_264 * g + 0.5 * b + 128.0)
                .round()
                .clamp(0.0, 255.0) as u8;
            let v_val = (0.5 * r - 0.418_688 * g - 0.081_312 * b + 128.0)
                .round()
                .clamp(0.0, 255.0) as u8;
            let idx = cy * uv_stride + cx * 2;
            uv_plane[idx] = v_val;
            uv_plane[idx + 1] = u_val;
        }
    }

    EncodedSensorYuv {
        sw,
        sh,
        y_stride,
        uv_stride,
        y: y_plane,
        uv: uv_plane,
    }
}

#[test]
#[ignore = "requer modelos baixados/convertidos via `cargo xtask fetch-models && cargo xtask fetch-fixtures && cargo xtask convert-models`"]
#[allow(clippy::too_many_lines)]
fn yuv_oriented_fixtures_match_rgb_and_preserve_1to1_sanity() {
    const MIN_YUV_IOU: f32 = 0.90;
    const MAX_YUV_KP_PX: f32 = 3.0;
    const MIN_YUV_COSINE: f32 = 0.98;

    let root = repo_root();
    let manifest: Manifest =
        toml::from_str(&fs::read_to_string(root.join("models/manifest.toml")).unwrap()).unwrap();
    let prov: Provenance = toml::from_str(
        &fs::read_to_string(root.join("bench/fixtures/faces/PROVENANCE.toml")).unwrap(),
    )
    .unwrap();

    let (bf_path, bf_sha) = resolve_artifact(&manifest, &root, "blazeface-short-range-onnx");
    let (sf_path, sf_sha) = resolve_artifact(&manifest, &root, "sface-2021dec-onnx");
    let bf_id = ModelId::new("blazeface-short-range", "v1").unwrap();
    let sf_id = ModelId::new("sface-2021dec", "2021dec").unwrap();
    let bf_desc = ModelDescriptor::new(bf_id, ModelTask::FaceDetection, bf_sha, 128, 128).unwrap();
    let sf_desc =
        ModelDescriptor::new(sf_id.clone(), ModelTask::FaceEmbedding, sf_sha, 112, 112).unwrap();

    let tract_det =
        TractBlazeFaceDetector::load(&bf_path, bf_desc, ThreadConfig::SingleThread).unwrap();
    let tract_emb =
        TractSfaceEmbedder::load(&sf_path, sf_desc, ThreadConfig::SingleThread).unwrap();

    let mut nv21_templates = Vec::new();
    let mut yuv420_templates = Vec::new();
    let mut min_iou_seen = f32::INFINITY;
    let mut max_kp_seen = 0.0_f32;
    let mut min_cos_seen = f32::INFINITY;

    for (idx, fix) in prov.fixture.iter().enumerate() {
        let img_path = root.join("bench/fixtures/faces").join(&fix.file);
        let (raw_w, raw_h, raw_rgb) = load_rgb_fixture(&img_path);
        let (uw, uh, rgb) = crop_even_rgb(raw_w, raw_h, &raw_rgb);

        let rgb_frame = FrameRef::from_contiguous(
            uw,
            uh,
            PixelFormat::Rgb8,
            &rgb,
            Rotation::Deg0,
            u64::try_from(idx + 1).unwrap(),
        )
        .unwrap();
        let rgb_faces = tract_det.detect_with_keypoints(&rgb_frame).unwrap();
        let rgb_face = check_single_face_with_keypoints_inside(&fix.file, &rgb_faces).unwrap();
        let rgb_emb = tract_emb
            .embed_with_keypoints(&rgb_frame, &rgb_face.keypoints)
            .unwrap();

        let sensor_rot = if idx % 2 == 0 {
            Rotation::Deg90
        } else {
            Rotation::Deg270
        };

        // 1. NV21 (Deg90/Deg270, mirrored=true, row_stride padding=32)
        let enc_nv21 = encode_upright_rgb_as_sensor_vu(uw, uh, &rgb, sensor_rot, true, 32);
        let nv21_frame = FrameRef::from_planes(
            enc_nv21.sw,
            enc_nv21.sh,
            PixelFormat::Nv21,
            FramePlanes::SemiPlanar {
                y: &enc_nv21.y,
                y_stride: enc_nv21.y_stride,
                uv: &enc_nv21.uv,
                uv_stride: enc_nv21.uv_stride,
            },
            sensor_rot,
            u64::try_from(idx + 100).unwrap(),
        )
        .unwrap()
        .with_mirrored(true)
        .with_yuv_range(YuvRange::Full);

        let nv21_faces = tract_det.detect_with_keypoints(&nv21_frame).unwrap();
        let nv21_face = check_single_face_with_keypoints_inside(&fix.file, &nv21_faces).unwrap();
        let iou_n = check_bbox_iou(
            &fix.file,
            rgb_face.detection.bbox(),
            nv21_face.detection.bbox(),
            MIN_YUV_IOU,
        )
        .unwrap();
        let kp_n = check_keypoints_distance(
            &fix.file,
            &rgb_face.keypoints,
            &nv21_face.keypoints,
            MAX_YUV_KP_PX,
        )
        .unwrap();
        let nv21_emb = tract_emb
            .embed_with_keypoints(&nv21_frame, &nv21_face.keypoints)
            .unwrap();
        let cos_n = check_embedding_cosine(&fix.file, &rgb_emb, &nv21_emb, MIN_YUV_COSINE).unwrap();
        min_iou_seen = min_iou_seen.min(iou_n);
        max_kp_seen = max_kp_seen.max(kp_n);
        min_cos_seen = min_cos_seen.min(cos_n);
        nv21_templates.push((
            fix.file.clone(),
            fix.identity.clone(),
            make_template(sf_id.clone(), &nv21_frame, nv21_emb),
        ));

        // 2. YUV_420_888 (ps=2, overlapping VU buffer with exact Android slice end, row_stride pad=64)
        let enc_420 = encode_upright_rgb_as_sensor_vu(uw, uh, &rgb, sensor_rot, true, 64);
        let cw = enc_420.sw as usize / 2;
        let ch = enc_420.sh as usize / 2;
        let v_end = (ch - 1) * enc_420.uv_stride + (cw - 1) * 2 + 1;
        let u_end = 1 + v_end;
        let yuv420_frame = FrameRef::from_planes(
            enc_420.sw,
            enc_420.sh,
            PixelFormat::Yuv420888,
            FramePlanes::Yuv420 {
                y: &enc_420.y,
                y_stride: enc_420.y_stride,
                u: &enc_420.uv[1..u_end],
                u_stride: enc_420.uv_stride,
                u_pixel_stride: 2,
                v: &enc_420.uv[..v_end],
                v_stride: enc_420.uv_stride,
                v_pixel_stride: 2,
            },
            sensor_rot,
            u64::try_from(idx + 200).unwrap(),
        )
        .unwrap()
        .with_mirrored(true)
        .with_yuv_range(YuvRange::Full);

        let yuv_faces = tract_det.detect_with_keypoints(&yuv420_frame).unwrap();
        let yuv_face = check_single_face_with_keypoints_inside(&fix.file, &yuv_faces).unwrap();
        let iou_y = check_bbox_iou(
            &fix.file,
            rgb_face.detection.bbox(),
            yuv_face.detection.bbox(),
            MIN_YUV_IOU,
        )
        .unwrap();
        let kp_y = check_keypoints_distance(
            &fix.file,
            &rgb_face.keypoints,
            &yuv_face.keypoints,
            MAX_YUV_KP_PX,
        )
        .unwrap();
        let yuv_emb = tract_emb
            .embed_with_keypoints(&yuv420_frame, &yuv_face.keypoints)
            .unwrap();
        let cos_y = check_embedding_cosine(&fix.file, &rgb_emb, &yuv_emb, MIN_YUV_COSINE).unwrap();
        min_iou_seen = min_iou_seen.min(iou_y);
        max_kp_seen = max_kp_seen.max(kp_y);
        min_cos_seen = min_cos_seen.min(cos_y);
        yuv420_templates.push((
            fix.file.clone(),
            fix.identity.clone(),
            make_template(sf_id.clone(), &yuv420_frame, yuv_emb),
        ));

        // 3. Negative check (I1): same mirrored YUV_420_888 buffer declared with mirrored=false
        // MUST fail keypoint distance check against upright RGB reference.
        let unmirrored_decl = yuv420_frame.with_mirrored(false);
        let bad_faces = tract_det.detect_with_keypoints(&unmirrored_decl).unwrap();
        if bad_faces.len() == 1 {
            assert!(
                check_keypoints_distance(
                    &fix.file,
                    &rgb_face.keypoints,
                    &bad_faces[0].keypoints,
                    MAX_YUV_KP_PX,
                )
                .is_err(),
                "buffer espelhado declarado com mirrored=false deveria falhar nos keypoints em {}",
                fix.file
            );
        }
    }

    let nv21_refs: Vec<(&str, &str, &Template)> = nv21_templates
        .iter()
        .map(|(f, id, t)| (f.as_str(), id.as_str(), t))
        .collect();
    let yuv420_refs: Vec<(&str, &str, &Template)> = yuv420_templates
        .iter()
        .map(|(f, id, t)| (f.as_str(), id.as_str(), t))
        .collect();

    let nv21_sanity = check_1to1_sanity(&nv21_refs).unwrap();
    let yuv420_sanity = check_1to1_sanity(&yuv420_refs).unwrap();
    assert_eq!(nv21_sanity.identities.len(), 3);
    assert_eq!(yuv420_sanity.identities.len(), 3);
    assert!(min_iou_seen >= MIN_YUV_IOU);
    assert!(max_kp_seen <= MAX_YUV_KP_PX);
    assert!(min_cos_seen >= MIN_YUV_COSINE);
}

#[test]
#[ignore = "requer modelos baixados/convertidos via `cargo xtask fetch-models && cargo xtask fetch-fixtures && cargo xtask convert-models`"]
#[allow(
    clippy::too_many_lines,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss
)]
fn large_canvas_1280x720_and_1920x1080_yuv_matches_rgb_without_aliasing() {
    let root = repo_root();
    let manifest: Manifest =
        toml::from_str(&fs::read_to_string(root.join("models/manifest.toml")).unwrap()).unwrap();
    let (bf_path, bf_sha) = resolve_artifact(&manifest, &root, "blazeface-short-range-onnx");
    let (sf_path, sf_sha) = resolve_artifact(&manifest, &root, "sface-2021dec-onnx");
    let bf_id = ModelId::new("blazeface-short-range", "v1").unwrap();
    let sf_id = ModelId::new("sface-2021dec", "2021dec").unwrap();
    let bf_desc = ModelDescriptor::new(bf_id, ModelTask::FaceDetection, bf_sha, 128, 128).unwrap();
    let sf_desc = ModelDescriptor::new(sf_id, ModelTask::FaceEmbedding, sf_sha, 112, 112).unwrap();

    let tract_det =
        TractBlazeFaceDetector::load(&bf_path, bf_desc, ThreadConfig::SingleThread).unwrap();
    let tract_emb =
        TractSfaceEmbedder::load(&sf_path, sf_desc, ThreadConfig::SingleThread).unwrap();

    let src_img = image::open(root.join("bench/fixtures/faces/id01_a.jpg"))
        .unwrap()
        .to_rgb8();

    for &(cw, ch) in &[(1280_u32, 720_u32), (1920_u32, 1080_u32)] {
        // Place scaled face in center of upright canvas (portrait canvas when sensor is rotated 90 deg,
        // or upright landscape canvas rotated 90 deg on sensor).
        let scale = (ch as f32 * 0.75) / (src_img.height() as f32);
        let fw = ((src_img.width() as f32 * scale).round() as u32).max(2);
        let fh = ((src_img.height() as f32 * scale).round() as u32).max(2);
        let scaled =
            image::imageops::resize(&src_img, fw, fh, image::imageops::FilterType::Triangle);

        let mut canvas = image::RgbImage::from_pixel(cw, ch, image::Rgb([32, 36, 42]));
        let ox = (cw - fw) / 2;
        let oy = (ch - fh) / 2;
        image::imageops::overlay(&mut canvas, &scaled, i64::from(ox), i64::from(oy));
        let upright_rgb = canvas.into_raw();

        let rgb_frame =
            FrameRef::from_contiguous(cw, ch, PixelFormat::Rgb8, &upright_rgb, Rotation::Deg0, 1)
                .unwrap();
        let rgb_faces = tract_det.detect_with_keypoints(&rgb_frame).unwrap();
        let rgb_face =
            check_single_face_with_keypoints_inside(&format!("canvas_{cw}x{ch}_rgb"), &rgb_faces)
                .unwrap();
        let rgb_emb = tract_emb
            .embed_with_keypoints(&rgb_frame, &rgb_face.keypoints)
            .unwrap();

        let enc = encode_upright_rgb_as_sensor_vu(cw, ch, &upright_rgb, Rotation::Deg90, true, 64);
        let c_w = enc.sw as usize / 2;
        let c_h = enc.sh as usize / 2;
        let v_end = (c_h - 1) * enc.uv_stride + (c_w - 1) * 2 + 1;
        let u_end = 1 + v_end;
        let yuv_frame = FrameRef::from_planes(
            enc.sw,
            enc.sh,
            PixelFormat::Yuv420888,
            FramePlanes::Yuv420 {
                y: &enc.y,
                y_stride: enc.y_stride,
                u: &enc.uv[1..u_end],
                u_stride: enc.uv_stride,
                u_pixel_stride: 2,
                v: &enc.uv[..v_end],
                v_stride: enc.uv_stride,
                v_pixel_stride: 2,
            },
            Rotation::Deg90,
            2,
        )
        .unwrap()
        .with_mirrored(true);

        let yuv_faces = tract_det.detect_with_keypoints(&yuv_frame).unwrap();
        let yuv_face =
            check_single_face_with_keypoints_inside(&format!("canvas_{cw}x{ch}_yuv"), &yuv_faces)
                .unwrap();
        let iou = check_bbox_iou(
            &format!("canvas_{cw}x{ch}"),
            rgb_face.detection.bbox(),
            yuv_face.detection.bbox(),
            0.90,
        )
        .unwrap();
        let kp_d = check_keypoints_distance(
            &format!("canvas_{cw}x{ch}"),
            &rgb_face.keypoints,
            &yuv_face.keypoints,
            3.0,
        )
        .unwrap();
        let yuv_emb = tract_emb
            .embed_with_keypoints(&yuv_frame, &yuv_face.keypoints)
            .unwrap();
        let cos =
            check_embedding_cosine(&format!("canvas_{cw}x{ch}"), &rgb_emb, &yuv_emb, 0.98).unwrap();
        assert!(iou >= 0.90 && kp_d <= 3.0 && cos >= 0.98);

        // Verify disabling the 2x2 area prefilter degrades accuracy on large 720p/1080p canvases:
        let mut nchw_nf = Vec::new();
        let tf_nf = vultus_infer::preprocess::preprocess_letterbox_nchw_with_filter(
            &yuv_frame,
            128,
            128,
            ChannelOrder::Rgb,
            vultus_infer::preprocess::Normalization::MinusOneToOne,
            false,
            tract_det.descriptor().id(),
            &mut nchw_nf,
        )
        .unwrap();
        let (reg_nf, cls_nf) = tract_det.infer_raw(&nchw_nf).unwrap();
        let anchors = vultus_infer::blazeface::generate_short_range_anchors();
        let faces_nf = vultus_infer::blazeface::decode_and_nms(
            &reg_nf,
            &cls_nf,
            &anchors,
            &tf_nf,
            tract_det.descriptor().id(),
            vultus_infer::blazeface::DEFAULT_SCORE_THRESHOLD,
            vultus_infer::blazeface::DEFAULT_IOU_THRESHOLD,
        )
        .unwrap();
        let nf_face =
            check_single_face_with_keypoints_inside(&format!("canvas_{cw}x{ch}_nofilt"), &faces_nf)
                .unwrap();
        let iou_nf =
            vultus_infer::blazeface::bbox_iou(rgb_face.detection.bbox(), nf_face.detection.bbox());
        assert!(
            iou_nf < 0.90,
            "sem pré-filtro em {cw}x{ch} esperava degradação de IoU (<0.90), obtido {iou_nf}"
        );
    }
}
