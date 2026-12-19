#![allow(missing_docs, clippy::unwrap_used)]

use proptest::prelude::*;
use vultus_core::error::ErrorCode;
use vultus_core::frame::{
    FrameOrientation, FramePlanes, FrameRef, PixelFormat, Rotation, YuvRange,
};
use vultus_core::model::ModelId;
use vultus_core::signals::{QualityAssessment, QualityGate, Score, SignalOrigin};
use vultus_core::template::{AcceptedCapture, Template, compare};

fn valid_model_string() -> impl Strategy<Value = String> {
    "[a-z0-9._-]{1,32}"
}

fn finite_non_zero_embedding(min_len: usize, max_len: usize) -> impl Strategy<Value = Vec<f32>> {
    prop::collection::vec(-100.0_f32..=100.0_f32, min_len..=max_len)
        .prop_filter("embedding must have non-zero magnitude", |v| {
            v.iter().any(|&x| x.abs() > 1e-4)
        })
}

fn make_capture() -> AcceptedCapture {
    static BUF: [u8; 4 * 4 * 3] = [0_u8; 4 * 4 * 3];
    let frame =
        FrameRef::from_contiguous(4, 4, PixelFormat::Rgb8, &BUF, Rotation::Deg0, 1).unwrap();
    let gate = QualityGate::new(Score::new(0.5).unwrap());
    let qa = QualityAssessment::new(Score::new(0.9).unwrap(), vec![], SignalOrigin::Heuristic);
    AcceptedCapture::try_new(qa, &frame, &gate).unwrap()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(10_000))]

    #[test]
    fn decode_arbitrary_bytes_never_panics(bytes in prop::collection::vec(any::<u8>(), 0..512)) {
        let _ = Template::decode(&bytes);
    }
}

proptest! {
    #[test]
    fn template_encode_decode_roundtrip(
        name in valid_model_string(),
        version in valid_model_string(),
        embedding in finite_non_zero_embedding(1, 128),
    ) {
        let cap = make_capture();
        let model = ModelId::new(name, version).unwrap();
        let tpl = Template::from_accepted_capture(&cap, model, embedding).unwrap();
        let encoded = tpl.encode().unwrap();
        let decoded = Template::decode(&encoded).unwrap();
        prop_assert_eq!(decoded, tpl);
    }

    #[test]
    fn compare_is_symmetric_and_bounded(
        dim in 1_usize..=64,
        raw_a in prop::collection::vec(-100.0_f32..=100.0_f32, 64),
        raw_b in prop::collection::vec(-100.0_f32..=100.0_f32, 64),
    ) {
        let va: Vec<f32> = raw_a.into_iter().take(dim).collect();
        let vb: Vec<f32> = raw_b.into_iter().take(dim).collect();
        prop_assume!(va.iter().any(|&x| x.abs() > 1e-4));
        prop_assume!(vb.iter().any(|&x| x.abs() > 1e-4));

        let cap = make_capture();
        let model = ModelId::new("prop-model", "1.0.0").unwrap();
        let ta = Template::from_accepted_capture(&cap, model.clone(), va).unwrap();
        let tb = Template::from_accepted_capture(&cap, model, vb).unwrap();

        let sim_ab = compare(&ta, &tb).unwrap();
        let sim_ba = compare(&tb, &ta).unwrap();

        prop_assert!((-1.0..=1.0).contains(&sim_ab.value()));
        prop_assert!((-1.0..=1.0).contains(&sim_ba.value()));
        prop_assert!((sim_ab.value() - sim_ba.value()).abs() <= 1e-5);
    }

    #[test]
    fn score_rejects_outside_unit_interval(val in any::<f32>()) {
        let res = Score::new(val);
        if val.is_finite() && (0.0..=1.0).contains(&val) {
            prop_assert!(res.is_ok());
        } else {
            prop_assert!(res.is_err());
        }
    }

    #[test]
    fn hostile_yuv420_frames_never_panic_and_validate_bounds(
        w in prop_oneof![0_u32..64, Just(u32::MAX), Just(u32::MAX - 1)],
        h in prop_oneof![0_u32..64, Just(u32::MAX), Just(u32::MAX - 1)],
        y_len in 0_usize..1024,
        u_len in 0_usize..512,
        v_len in 0_usize..512,
        y_stride in prop_oneof![0_usize..128, Just(usize::MAX)],
        u_stride in prop_oneof![0_usize..128, Just(usize::MAX)],
        v_stride in prop_oneof![0_usize..128, Just(usize::MAX)],
        u_ps in 0_usize..=4,
        v_ps in 0_usize..=4,
        rot_idx in 0_usize..4,
        mirrored in any::<bool>(),
        limited in any::<bool>(),
    ) {
        let rotations = [Rotation::Deg0, Rotation::Deg90, Rotation::Deg180, Rotation::Deg270];
        let rot = rotations[rot_idx];
        let y = vec![128_u8; y_len];
        let u = vec![128_u8; u_len];
        let v = vec![128_u8; v_len];

        let res = FrameRef::from_planes(
            w,
            h,
            PixelFormat::Yuv420888,
            FramePlanes::Yuv420 {
                y: &y,
                y_stride,
                u: &u,
                u_stride,
                u_pixel_stride: u_ps,
                v: &v,
                v_stride,
                v_pixel_stride: v_ps,
            },
            rot,
            42,
        )
        .map(|f| {
            f.with_orientation(FrameOrientation::new(rot, mirrored))
                .with_yuv_range(if limited { YuvRange::Limited } else { YuvRange::Full })
        });

        match res {
            Ok(frame) => {
                let wu = usize::try_from(w).unwrap();
                let hu = usize::try_from(h).unwrap();
                prop_assert!(w > 0 && h > 0 && w.is_multiple_of(2) && h.is_multiple_of(2));
                prop_assert!(u_ps == 1 || u_ps == 2);
                prop_assert!(v_ps == 1 || v_ps == 2);
                // Every valid coordinate in Y, U, V must be in-bounds.
                let last_y = (hu - 1) * y_stride + (wu - 1);
                let cw = wu / 2;
                let ch = hu / 2;
                let last_u = (ch - 1) * u_stride + (cw - 1) * u_ps;
                let last_v = (ch - 1) * v_stride + (cw - 1) * v_ps;
                prop_assert!(last_y < y.len());
                prop_assert!(last_u < u.len());
                prop_assert!(last_v < v.len());
                prop_assert_eq!(frame.is_mirrored(), mirrored);
            }
            Err(e) => {
                prop_assert_eq!(e.code(), ErrorCode::InvalidFrame);
            }
        }
    }

    #[test]
    fn hostile_contiguous_frames_never_panic(
        w in prop_oneof![0_u32..32, Just(u32::MAX)],
        h in prop_oneof![0_u32..32, Just(u32::MAX)],
        fmt_idx in 0_usize..6,
        buf_len in 0_usize..1024,
    ) {
        let formats = [
            PixelFormat::Nv21,
            PixelFormat::Nv12,
            PixelFormat::I420,
            PixelFormat::Yuv420888,
            PixelFormat::Rgb8,
            PixelFormat::Bgra8,
        ];
        let buf = vec![0_u8; buf_len];
        let _ = FrameRef::from_contiguous(w, h, formats[fmt_idx], &buf, Rotation::Deg0, 1);
    }
}
