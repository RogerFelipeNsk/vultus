//! Minimal binary probe for measuring stripped release binary size of `rt-ort` (`AC7`).

#![forbid(unsafe_code)]

use std::hint::black_box;
use std::path::Path;
use std::process::ExitCode;

use vultus_core::model::{FaceDetector, FaceEmbedder, ModelDescriptor, ModelId, ModelTask};
use vultus_infer::ThreadConfig;
use vultus_infer::ort_rt::{OrtBlazeFaceDetector, OrtSfaceEmbedder};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 4 {
        return ExitCode::SUCCESS;
    }
    let Some(bf_path) = args.get(1) else {
        return ExitCode::FAILURE;
    };
    let Some(sf_path) = args.get(2) else {
        return ExitCode::FAILURE;
    };
    let Some(dylib_path) = args.get(3) else {
        return ExitCode::FAILURE;
    };

    let Ok(bf_id) = ModelId::new("blazeface-short-range", "v1") else {
        return ExitCode::FAILURE;
    };
    let Ok(bf_desc) = ModelDescriptor::new(bf_id, ModelTask::FaceDetection, [0; 32], 128, 128)
    else {
        return ExitCode::FAILURE;
    };
    let Ok(sf_id) = ModelId::new("sface-2021dec", "2021dec") else {
        return ExitCode::FAILURE;
    };
    let Ok(sf_desc) = ModelDescriptor::new(sf_id, ModelTask::FaceEmbedding, [0; 32], 112, 112)
    else {
        return ExitCode::FAILURE;
    };

    let det = OrtBlazeFaceDetector::load(
        Path::new(bf_path),
        Path::new(dylib_path),
        bf_desc,
        ThreadConfig::SingleThread,
    );
    let emb = OrtSfaceEmbedder::load(
        Path::new(sf_path),
        Path::new(dylib_path),
        sf_desc,
        ThreadConfig::SingleThread,
    );
    if let (Ok(d), Ok(e)) = (det, emb) {
        black_box(d.descriptor());
        black_box(e.descriptor());
    }
    ExitCode::SUCCESS
}
