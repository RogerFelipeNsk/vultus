//! FFI and Android JNI boundary crate forwarding synthetic/camera frames into the
//! T07 pipeline (`vultus-core` + `vultus-infer` `rt-tract`) without retaining caller buffers
//! or logging biometric data (`REQ-PLT-001`, `REQ-PLT-005`, `REQ-CAP-002`, `REQ-CAP-009`,
//! `REQ-PRV-003`, `REQ-PRV-004`).

#![deny(unsafe_code)]

pub mod android_storage;
pub mod auto_capture_bridge;
pub mod c_abi;
pub mod engine;
pub mod error;
pub mod frame;
#[cfg(not(target_os = "ios"))]
pub mod jni_bridge;
#[cfg(all(feature = "android-storage-harness", not(target_os = "ios")))]
pub mod storage_harness;
