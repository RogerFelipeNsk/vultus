use std::fs;
use std::path::Path;
use std::process::Command;

use sha2::{Digest, Sha256};

use crate::gates::GateCtx;

const VECTORS_REL_PATH: &str = "crates/vultus-infer/tests/data/yuv_opencv_vectors.bin";

const PY_GEN_SCRIPT: &str = r#"
import struct
import sys
import cv2
import numpy as np

out_path = sys.argv[1]
rng = np.random.default_rng(20261215)

W, H = 16, 12  # non-square even dimensions
CW, CH = W // 2, H // 2
Y_PAD = 4
UV_PAD = 4

def make_asymmetric_yuv(seed_offset: int, range_mode: str):
    # Create rich non-symmetric pattern (gradients + corner markers + pseudo-random chroma)
    # so U<->V swap, double rotation, and ignored mirror all cause large errors.
    yy, xx = np.mgrid[0:H, 0:W]
    if range_mode == "full":
        y = ((xx * 13 + yy * 17 + seed_offset * 31) % 240 + 8).astype(np.uint8)
        u = rng.integers(24, 232, size=(CH, CW), dtype=np.uint8)
        v = rng.integers(24, 232, size=(CH, CW), dtype=np.uint8)
        # Force strong asymmetric U/V blobs (U != V) in distinct quadrants
        u[0:3, 0:4] = 220
        v[0:3, 0:4] = 50
        u[3:6, 4:8] = 40
        v[3:6, 4:8] = 215
    else:
        y = ((xx * 11 + yy * 15 + seed_offset * 29) % 200 + 20).astype(np.uint8)
        u = rng.integers(24, 232, size=(CH, CW), dtype=np.uint8)
        v = rng.integers(24, 232, size=(CH, CW), dtype=np.uint8)
        u[0:3, 0:4] = 210
        v[0:3, 0:4] = 45
        u[3:6, 4:8] = 45
        v[3:6, 4:8] = 210
    return y, u, v

def apply_orientation(rgb: np.ndarray, rot_deg: int, mirrored: bool) -> np.ndarray:
    if rot_deg == 0:
        out = rgb.copy()
    elif rot_deg == 90:
        out = cv2.rotate(rgb, cv2.ROTATE_90_CLOCKWISE)
    elif rot_deg == 180:
        out = cv2.rotate(rgb, cv2.ROTATE_180)
    elif rot_deg == 270:
        out = cv2.rotate(rgb, cv2.ROTATE_90_COUNTERCLOCKWISE)
    else:
        raise ValueError(rot_deg)
    if mirrored:
        out = cv2.flip(out, 1)
    return out

def pad_rows(plane_2d: np.ndarray, stride: int, fill: int = 0xA5) -> bytes:
    rows, cols = plane_2d.shape
    assert stride >= cols
    buf = np.full((rows, stride), fill, dtype=np.uint8)
    buf[:, :cols] = plane_2d
    return buf.tobytes()

def cv_yuv_to_rgb(y: np.ndarray, u: np.ndarray, v: np.ndarray, fmt: str, range_mode: str) -> np.ndarray:
    if range_mode == "full":
        u_up = np.repeat(np.repeat(u, 2, axis=0), 2, axis=1)
        v_up = np.repeat(np.repeat(v, 2, axis=0), 2, axis=1)
        ycrcb = np.stack([y, v_up, u_up], axis=-1)
        return cv2.cvtColor(ycrcb, cv2.COLOR_YCrCb2RGB)
    else:
        if fmt == "nv21":
            uv = np.empty((CH, W), dtype=np.uint8)
            uv[:, 0::2] = v
            uv[:, 1::2] = u
            packed = np.vstack([y, uv])
            return cv2.cvtColor(packed, cv2.COLOR_YUV2RGB_NV21)
        elif fmt == "nv12":
            uv = np.empty((CH, W), dtype=np.uint8)
            uv[:, 0::2] = u
            uv[:, 1::2] = v
            packed = np.vstack([y, uv])
            return cv2.cvtColor(packed, cv2.COLOR_YUV2RGB_NV12)
        else:
            # I420 / YUV420888
            u_flat = u.reshape(-1)
            v_flat = v.reshape(-1)
            uv_rows = np.concatenate([u_flat, v_flat]).reshape(CH, W)
            packed = np.vstack([y, uv_rows])
            return cv2.cvtColor(packed, cv2.COLOR_YUV2RGB_I420)

cases = []

# 1. All formats x both ranges at Deg0, nomirror + Deg90, mirrored
for fmt_idx, fmt in enumerate(["nv21", "nv12", "i420", "yuv420_ps2", "yuv420_ps1"]):
    for range_idx, range_mode in enumerate(["full", "limited"]):
        for rot_deg, mirrored in [(0, False), (90, True)]:
            y, u, v = make_asymmetric_yuv(fmt_idx * 10 + range_idx, range_mode)
            rgb_0 = cv_yuv_to_rgb(y, u, v, fmt, range_mode)
            rgb_out = apply_orientation(rgb_0, rot_deg, mirrored)

            y_stride = W + Y_PAD
            y_bytes = pad_rows(y, y_stride, 0x5A)

            if fmt == "nv21":
                uv_2d = np.empty((CH, W), dtype=np.uint8)
                uv_2d[:, 0::2] = v
                uv_2d[:, 1::2] = u
                uv_stride = W + UV_PAD
                u_bytes = pad_rows(uv_2d, uv_stride, 0x3C)
                v_bytes = b""
            elif fmt == "nv12":
                uv_2d = np.empty((CH, W), dtype=np.uint8)
                uv_2d[:, 0::2] = u
                uv_2d[:, 1::2] = v
                uv_stride = W + UV_PAD
                u_bytes = pad_rows(uv_2d, uv_stride, 0x3C)
                v_bytes = b""
            elif fmt == "yuv420_ps2":
                # Overlapping VU buffer with stride W + UV_PAD and exact Android remaining-length end
                uv_stride = W + UV_PAD
                uv_2d = np.full((CH, uv_stride), 0x7E, dtype=np.uint8)
                uv_2d[:, 0:W:2] = v
                uv_2d[:, 1:W:2] = u
                raw_uv = uv_2d.tobytes()
                # V starts at 0, ends at (CH-1)*uv_stride + (CW-1)*2 + 1
                v_end = (CH - 1) * uv_stride + (CW - 1) * 2 + 1
                u_end = 1 + (CH - 1) * uv_stride + (CW - 1) * 2 + 1
                v_bytes = raw_uv[0:v_end]
                u_bytes = raw_uv[1:u_end]
            else:
                # i420 or yuv420_ps1
                uv_stride = CW + UV_PAD
                u_bytes = pad_rows(u, uv_stride, 0x3C)
                v_bytes = pad_rows(v, uv_stride, 0x4D)

            tag = f"{fmt}_{range_mode}_rot{rot_deg}_{'mirror' if mirrored else 'nomirror'}"
            cases.append((tag, fmt_idx, range_idx, rot_deg, 1 if mirrored else 0, W, H, y_stride, uv_stride, y_bytes, u_bytes, v_bytes, rgb_out))

# 2. All 8 (Rotation x mirrored) combinations on YUV_420_888 ps=2 (full) and NV21 (limited)
for rot_deg in [0, 90, 180, 270]:
    for mirrored in [False, True]:
        if (rot_deg, mirrored) in [(0, False), (90, True)]:
            continue
        for fmt_idx, fmt, range_idx, range_mode in [(3, "yuv420_ps2", 0, "full"), (0, "nv21", 1, "limited")]:
            y, u, v = make_asymmetric_yuv(rot_deg + (1 if mirrored else 0) + fmt_idx, range_mode)
            rgb_0 = cv_yuv_to_rgb(y, u, v, fmt, range_mode)
            rgb_out = apply_orientation(rgb_0, rot_deg, mirrored)
            y_stride = W + Y_PAD
            uv_stride = W + UV_PAD
            y_bytes = pad_rows(y, y_stride, 0x5A)
            if fmt == "nv21":
                uv_2d = np.empty((CH, W), dtype=np.uint8)
                uv_2d[:, 0::2] = v
                uv_2d[:, 1::2] = u
                u_bytes = pad_rows(uv_2d, uv_stride, 0x3C)
                v_bytes = b""
            else:
                uv_2d = np.full((CH, uv_stride), 0x7E, dtype=np.uint8)
                uv_2d[:, 0:W:2] = v
                uv_2d[:, 1:W:2] = u
                raw_uv = uv_2d.tobytes()
                v_end = (CH - 1) * uv_stride + (CW - 1) * 2 + 1
                u_end = 1 + (CH - 1) * uv_stride + (CW - 1) * 2 + 1
                v_bytes = raw_uv[0:v_end]
                u_bytes = raw_uv[1:u_end]
            tag = f"{fmt}_{range_mode}_rot{rot_deg}_{'mirror' if mirrored else 'nomirror'}"
            cases.append((tag, fmt_idx, range_idx, rot_deg, 1 if mirrored else 0, W, H, y_stride, uv_stride, y_bytes, u_bytes, v_bytes, rgb_out))

with open(out_path, "wb") as f:
    f.write(b"VYUV")
    f.write(struct.pack("<HH", 1, len(cases)))
    for (tag, fmt_idx, range_idx, rot_deg, mir, w, h, ys, uvs, yb, ub, vb, rgb) in cases:
        tb = tag.encode("utf-8")
        uh, uw, _ = rgb.shape
        rb = np.ascontiguousarray(rgb, dtype=np.uint8).tobytes()
        f.write(struct.pack("<H", len(tb)))
        f.write(tb)
        f.write(struct.pack("<BBHBIIIIIII", fmt_idx, range_idx, rot_deg, mir, w, h, ys, uvs, len(yb), len(ub), len(vb)))
        f.write(yb)
        f.write(ub)
        f.write(vb)
        f.write(struct.pack("<III", uw, uh, len(rb)))
        f.write(rb)

print(f"generated {len(cases)} vectors -> {out_path}")
"#;

/// Deterministically generates `OpenCV` YUV reference test vectors via `uv` with pinned versions.
pub fn run_gen_yuv_vectors(ctx: &GateCtx) -> Result<(), String> {
    let out_path = ctx.repo_root.join(VECTORS_REL_PATH);
    if let Some(parent) = out_path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("falha ao criar diretório {}: {e}", parent.display()))?;
    }

    let out_str = out_path.to_string_lossy().into_owned();
    println!(
        "$ PYTHONHASHSEED=0 uv run --with opencv-python-headless==4.11.0.86 --with numpy==2.2.3 -- python3 -c <gen> {out_str}"
    );
    let output = Command::new("uv")
        .env("PYTHONHASHSEED", "0")
        .args([
            "run",
            "--with",
            "opencv-python-headless==4.11.0.86",
            "--with",
            "numpy==2.2.3",
            "--",
            "python3",
            "-c",
            PY_GEN_SCRIPT,
            &out_str,
        ])
        .output()
        .map_err(|e| format!("falha ao iniciar `uv`: {e}"))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "`uv` falhou ao gerar vetores OpenCV ({}): {}",
            output.status,
            stderr.trim()
        ));
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    if !stdout.trim().is_empty() {
        println!("{}", stdout.trim());
    }

    let bytes = fs::read(&out_path)
        .map_err(|e| format!("falha ao ler arquivo gerado {}: {e}", out_path.display()))?;
    let sha = Sha256::digest(&bytes);
    let hex: String = sha.iter().fold(String::with_capacity(64), |mut acc, b| {
        use std::fmt::Write as _;
        let _ = write!(acc, "{b:02x}");
        acc
    });
    println!(
        "ok: {} ({} bytes, sha256={hex})",
        Path::new(VECTORS_REL_PATH).display(),
        bytes.len()
    );
    Ok(())
}
