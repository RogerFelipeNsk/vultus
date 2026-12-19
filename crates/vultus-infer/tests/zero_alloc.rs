//! Dedicated integration test proving zero heap allocations per frame in steady state
//! using `stats_alloc` (`#[global_allocator]`, zero `unsafe` in workspace code).

#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used)]

use std::alloc::System;

use stats_alloc::{INSTRUMENTED_SYSTEM, Region, StatsAlloc};
use vultus_core::frame::{FramePlanes, FrameRef, PixelFormat, Rotation, YuvRange};
use vultus_core::model::ModelId;
use vultus_infer::align::align_face_112x112_into;
use vultus_infer::preprocess::{
    ChannelOrder, Normalization, Point2f, preprocess_letterbox_nchw_into,
};
use vultus_infer::yuv::{FrameScratch, convert_frame_to_rgb_into};

#[global_allocator]
static GLOBAL: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;

#[test]
#[allow(clippy::too_many_lines)]
fn steady_state_yuv_pipeline_performs_zero_allocations_per_frame() {
    let model_id = ModelId::new("alloc-probe", "1.0.0").unwrap();
    let (w, h) = (1280_u32, 720_u32);
    let y_stride = 1344_usize;
    let uv_stride = 1344_usize;
    let y_plane = vec![110_u8; h as usize * y_stride];
    let uv_plane = vec![128_u8; (h as usize / 2) * uv_stride];

    let frame_nv21 = FrameRef::from_planes(
        w,
        h,
        PixelFormat::Nv21,
        FramePlanes::SemiPlanar {
            y: &y_plane,
            y_stride,
            uv: &uv_plane,
            uv_stride,
        },
        Rotation::Deg90,
        1,
    )
    .unwrap()
    .with_mirrored(true)
    .with_yuv_range(YuvRange::Full);

    let frame_420 = FrameRef::from_planes(
        w,
        h,
        PixelFormat::Yuv420888,
        FramePlanes::Yuv420 {
            y: &y_plane,
            y_stride,
            u: &uv_plane[1..],
            u_stride: uv_stride,
            u_pixel_stride: 2,
            v: &uv_plane[..uv_plane.len() - 1],
            v_stride: uv_stride,
            v_pixel_stride: 2,
        },
        Rotation::Deg270,
        2,
    )
    .unwrap()
    .with_mirrored(true)
    .with_yuv_range(YuvRange::Limited);

    let kps = [
        Point2f::new(260.0, 420.0),
        Point2f::new(460.0, 420.0),
        Point2f::new(360.0, 560.0),
        Point2f::new(360.0, 680.0),
        Point2f::new(200.0, 460.0),
        Point2f::new(520.0, 460.0),
    ];

    let mut scratch = FrameScratch::with_inference_capacity();

    // Warmup: size all reusable buffers before measuring steady state.
    preprocess_letterbox_nchw_into(
        &frame_nv21,
        128,
        128,
        ChannelOrder::Rgb,
        Normalization::MinusOneToOne,
        &model_id,
        &mut scratch.detector_nchw,
    )
    .unwrap();
    align_face_112x112_into(
        &frame_nv21,
        &kps,
        ChannelOrder::Bgr,
        &model_id,
        &mut scratch.align_nchw,
    )
    .unwrap();
    convert_frame_to_rgb_into(&frame_nv21, &mut scratch.rgb_u8, &model_id).unwrap();

    // Steady-state measurement across 10 frames alternating NV21 and YUV_420_888 ps=2:
    let region = Region::new(GLOBAL);
    for idx in 0..10_u32 {
        let frame = if idx % 2 == 0 {
            &frame_nv21
        } else {
            &frame_420
        };
        preprocess_letterbox_nchw_into(
            frame,
            128,
            128,
            ChannelOrder::Rgb,
            Normalization::MinusOneToOne,
            &model_id,
            &mut scratch.detector_nchw,
        )
        .unwrap();
        align_face_112x112_into(
            frame,
            &kps,
            ChannelOrder::Bgr,
            &model_id,
            &mut scratch.align_nchw,
        )
        .unwrap();
        convert_frame_to_rgb_into(frame, &mut scratch.rgb_u8, &model_id).unwrap();
    }
    let stats = region.change();

    assert_eq!(
        stats.allocations, 0,
        "esperado 0 alocações em regime, obtido {}",
        stats.allocations
    );
    assert_eq!(
        stats.reallocations, 0,
        "esperado 0 realocações em regime, obtido {}",
        stats.reallocations
    );
    assert_eq!(
        stats.bytes_allocated, 0,
        "esperado 0 bytes alocados em regime, obtido {}",
        stats.bytes_allocated
    );
}
