//! Verified model weight loading against [`ModelDescriptor::expected_sha256`] (`REQ-MOD-007`).

use std::fs::File;
use std::io::Read;
use std::path::Path;

use sha2::{Digest, Sha256};
use vultus_core::model::{InferenceError, InferenceErrorKind, ModelDescriptor};

const READ_CHUNK_BYTES: usize = 16 * 1024;

/// Reads a model file from `path` and validates its SHA-256 digest against `descriptor`
/// before returning the verified bytes (`REQ-MOD-007`).
///
/// # Errors
///
/// Returns [`InferenceErrorKind::ModelNotLoaded`] if the file cannot be opened or read, or
/// [`InferenceErrorKind::IntegrityCheckFailed`] if the SHA-256 digest does not match.
pub fn verify_and_read_model(
    path: &Path,
    descriptor: &ModelDescriptor,
) -> Result<Vec<u8>, InferenceError> {
    let model_id = descriptor.id().clone();
    let mut file = File::open(path).map_err(|e| {
        InferenceError::new(
            InferenceErrorKind::ModelNotLoaded,
            model_id.clone(),
            format!("falha ao abrir arquivo de modelo {}: {e}", path.display()),
        )
    })?;

    let initial_cap = file
        .metadata()
        .ok()
        .and_then(|m| usize::try_from(m.len()).ok())
        .unwrap_or(0);
    let mut bytes = Vec::with_capacity(initial_cap);
    let mut hasher = Sha256::new();
    let mut buf = [0_u8; READ_CHUNK_BYTES];

    loop {
        let n = file.read(&mut buf).map_err(|e| {
            InferenceError::new(
                InferenceErrorKind::ModelNotLoaded,
                model_id.clone(),
                format!("falha ao ler arquivo de modelo {}: {e}", path.display()),
            )
        })?;
        if n == 0 {
            break;
        }
        if let Some(chunk) = buf.get(..n) {
            hasher.update(chunk);
            bytes.extend_from_slice(chunk);
        }
    }

    let actual: [u8; 32] = hasher.finalize().into();
    if &actual != descriptor.expected_sha256() {
        return Err(InferenceError::new(
            InferenceErrorKind::IntegrityCheckFailed,
            model_id,
            format!(
                "SHA-256 divergente em {}: esperado {}, obtido {}",
                path.display(),
                hex_32(descriptor.expected_sha256()),
                hex_32(&actual),
            ),
        ));
    }

    Ok(bytes)
}

fn hex_32(bytes: &[u8; 32]) -> String {
    use core::fmt::Write as _;
    let mut out = String::with_capacity(64);
    for b in bytes {
        let _ = write!(out, "{b:02x}");
    }
    out
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    use sha2::{Digest, Sha256};
    use vultus_core::model::{InferenceErrorKind, ModelDescriptor, ModelId, ModelTask};

    use super::verify_and_read_model;

    #[test]
    fn rejects_single_byte_tampering_with_integrity_error() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let path = std::env::temp_dir().join(format!("vultus-loader-test-{nanos}.bin"));
        let payload = b"vultus-model-bytes-for-integrity-test";
        fs::write(&path, payload).unwrap();

        let digest: [u8; 32] = Sha256::digest(payload).into();
        let id = ModelId::new("test-model", "1.0.0").unwrap();
        let desc = ModelDescriptor::new(id, ModelTask::FaceDetection, digest, 128, 128).unwrap();

        let ok_bytes = verify_and_read_model(&path, &desc).unwrap();
        assert_eq!(ok_bytes, payload);

        let mut tampered = payload.to_vec();
        *tampered.get_mut(5).unwrap() ^= 0x01;
        fs::write(&path, tampered).unwrap();

        let err = verify_and_read_model(&path, &desc).unwrap_err();
        assert_eq!(err.kind(), InferenceErrorKind::IntegrityCheckFailed);

        let _ = fs::remove_file(&path);
    }
}
