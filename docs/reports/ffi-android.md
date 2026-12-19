# Relatório de FFI e Empacotamento Android (T08)

**Data:** 2026-12-16\
**Escopo:** Comparação executável no host entre UniFFI e C ABI manual ([`REQ-PLT-005`](../requirements/REQUIREMENTS.md)), atualização do [`ADR-0009`](../adr/0009-spike-ios-ffi-runtimes-nnapi.md), isolamento da fronteira FFI em [`crates/vultus-ffi`](../../crates/vultus-ffi/Cargo.toml), empacotamento AAR release para `arm64-v8a` e `armeabi-v7a`, compilação do consumidor mínimo e validação automatizada via `cargo xtask android`.\
**Especificação de referência:** [`docs/specs/frame-pipeline.md`](../specs/frame-pipeline.md) e [`ADR-0011`](../adr/0011-runtime-de-inferencia-poc.md).

---

## 1. Comparação UniFFI vs. C ABI manual no host (`AC1`)

Ambos os protótipos foram implementados em [`bench/ffi/`](../../bench/ffi/README.md) executando exatamente a mesma operação real da T07 (`FrameRef::from_planes` + `preprocess_letterbox_nchw_into` e inferência completa `TractBlazeFaceDetector` + `TractSfaceEmbedder` com verificação SHA-256) no host `Apple M1 Pro` (`macos-arm64`, `rustc 1.100.1`, perfil `release` com `lto = "fat"`, `codegen-units = 1`, `panic = "abort"`, `strip = "symbols"`).

- **C ABI manual ([`bench/ffi/c_abi_proto`](../../bench/ffi/c_abi_proto/Cargo.toml)):** `cdylib` (`13 358 496 B` no host) expondo [`vultus_c_abi.h`](../../bench/ffi/c_abi_proto/include/vultus_c_abi.h), executado por drivers reais em **C (`clang -O2`)** e **Swift (`swiftc -O`)**.
- **UniFFI `0.33.0` ([`bench/ffi/uniffi_proto`](../../bench/ffi/uniffi_proto/Cargo.toml)):** `cdylib` (`13 414 448 B` no host, isolado fora de `[workspace.members]` por usar licença `MPL-2.0`), com bindings gerados via `uniffi-bindgen` para **Swift** (`1 282` linhas em `vultus_uniffi_proto.swift` + `vultus_uniffi_protoFFI.h`) e **Kotlin** (`1 912` linhas em `vultus_uniffi_proto.kt`), executado por driver real em **Swift (`swiftc -O`)**.

### 1.1 Equivalência funcional e de erros (mesmas entradas)

| Cenário | C ABI (C) | C ABI (Swift) | UniFFI (Swift) |
|---|---|---|---|
| Frame sintético `1280×720 NV21` (`Deg90`, `mirrored=true`, `Full`) | `upright=720x1280`, `tensor_len=49152`, `digest=0xcfcbe4e567011dd9` | `upright=720x1280`, `tensor_len=49152`, `digest=0xcfcbe4e567011dd9` | `upright=720x1280`, `tensor_len=49152`, `digest=0xcfcbe4e567011dd9` |
| Stride inválido (`y_stride = 640 < 1280`) | `1001` (`VLT_INVALID_FRAME`) + hint acionável | `1001` (`VLT_INVALID_FRAME`) + hint acionável | `1001` (`VLT_INVALID_FRAME`) + hint acionável |
| Rotação inválida (`45°`) | `1001` (`VLT_INVALID_FRAME`) | `1001` (`VLT_INVALID_FRAME`) | `1001` (`VLT_INVALID_FRAME`) |
| SHA-256 divergente na carga de modelo | `5001` (`VLT_INFERENCE_FAILED`) | `5001` (`VLT_INFERENCE_FAILED`) | `5001` (`VLT_INFERENCE_FAILED`) |
| `analyze_frame` sintético `1280×720 NV21` (`tract`) | `faces=0`, `tensor_digest=0xcfcbe4e567011dd9` | `faces=0`, `tensor_digest=0xcfcbe4e567011dd9` | `faces=0`, `tensor_digest=0xcfcbe4e567011dd9` |
| `analyze_frame` fixture `id01_a.jpg` (`400×614 RGB8`) | `faces=1`, `conf=0.9811`, `bbox=(113.0642,154.5025,216.5782,215.5592)`, `emb_len=128`, `emb_digest=0x5047b98b697dc951` | idêntico bit a bit | idêntico bit a bit |

### 1.2 Custo medido, cópias, ownership e impacto em Kotlin/Swift

Medido com o mesmo payload `1280×720 NV21` (`921 600 B` Y + `460 800 B` UV = `1 382 400 B`):

| Métrica | C ABI (C `clang -O2`) | C ABI (Swift `swiftc -O`) | UniFFI `0.33.0` (Swift `swiftc -O`) |
|---|---:|---:|---:|
| `preprocess_frame` `p50` (50 warmup, 300 iters) | **`410.00 µs`** | **`398.79 µs`** | `3446.83 µs` (`8.6×` mais lento) |
| `preprocess_frame` `p95` (50 warmup, 300 iters) | **`458.00 µs`** | **`429.96 µs`** | `3524.08 µs` |
| `preprocess_frame` `mean` | **`415.37 µs`** | **`404.47 µs`** | `3437.52 µs` |
| `analyze_frame` sintético `p50 / p95` (5 warmup, 20 iters) | **`2705.00 / 2887.00 µs`** | **`2657.83 / 2823.71 µs`** | `5468.79 / 5578.92 µs` (`+2.81 ms` overhead) |
| Cópias do payload por chamada | **`0`** (ponteiros emprestados) | **`0`** (`withUnsafeBufferPointer`) | **`2`+** (`Data` -> `[UInt8]` -> `RustBuffer` -> `Vec<u8>`) |
| Ownership e ciclo de vida | Handle opaco `vultus_engine_create`/`destroy`; POD `VultusFrameResult` sem alloc; `vultus_error_free` | Idem via bridging header | `Arc` gerenciado por `handle: UInt64` + `uniffiCloneHandle()` por chamada |
| Tratamento de erros | `int32_t` + `VultusProtoError` (`numeric_code`, `code_str`, `message`, `hint`) | Idem | `enum UniffiProtoError` tipado gerado (`throws`) |
| Impacto em Kotlin (Android) | Requer ponte JNI manual (~350 linhas), mas permite **zero-copy** com `ByteBuffer.allocateDirect` e **zero dependências** externas no AAR | N/A | Gera `1 912` linhas acopladas a **`net.java.dev.jna:jna`** (reflection/FFI dispatch + cópia de buffers via `RustBuffer`) |
| Impacto em Swift (iOS) | Bridging header C enxuto (`vultus_ffi.h`) com `withUnsafeBytes` zero-copy | Idem | Ergonomia imediata, porém cópias obrigatórias em frames (`FfiConverterData.write`) |
| Licença / `cargo deny` | `LicenseRef-Proprietary` (zero novas deps além de `jni` `MIT OR Apache-2.0`) | `LicenseRef-Proprietary` | `uniffi 0.33.0` é **`MPL-2.0`** (incompatível com `deny.toml` sem copyleft) |

**Decisão registrada no [`ADR-0009`](../adr/0009-spike-ios-ffi-runtimes-nnapi.md):** adotar **C ABI manual + JNI direta (`crates/vultus-ffi`)**, mantendo passagem zero-copy (`ByteBuffer.allocateDirect` no Android e ponteiros emprestados na C ABI para futuro iOS), zero dependência de JNA/MPL-2.0 e overhead sub-microssegundo na fronteira.

---

## 2. Isolamento de `unsafe`, `panic=abort` e privacidade (`AC2`)

- `vultus-core`, `vultus-infer` e `xtask` permanecem intactos com `unsafe_code = "forbid"`.
- `crates/vultus-ffi` aplica `unsafe_code = "deny"` no crate inteiro e `#[allow(unsafe_code)]` **estritamente por item** nos pontos de fronteira FFI de [`c_abi.rs`](../../crates/vultus-ffi/src/c_abi.rs) e [`jni_bridge.rs`](../../crates/vultus-ffi/src/jni_bridge.rs), mantendo `missing_docs`, `pedantic`, `unwrap_used = "deny"`, `expect_used = "deny"`, `panic = "deny"`, `indexing_slicing = "deny"`, `print_stdout = "deny"` e `print_stderr = "deny"`.
- **Invariantes verificados:**
  - Buffers de entrada (`ByteBuffer` direto via `GetDirectBufferAddress` respeitando exatamente a janela `[position, limit)` sem alterar o cursor nem copiar bytes, ou ponteiros C) são emprestados apenas durante a chamada síncrona, sem retenção em `static` ou structs e assumindo ausência de mutação concorrente durante a chamada.
  - Handles JNI usam registro `Mutex<HashMap<i64, Arc<VultusEngine>>>` (sem cast de ponteiro bruto em `jlong`, imune a use-after-free/double-free).
  - `catch_unwind` + `VultusErrorPolicy` na fronteira JNI e proibição de `panic` em código de produção garantem que nenhum unwind atravesse a fronteira mesmo fora do perfil `release` (`panic = "abort"`).
  - Nenhum payload de frame ou vetor de embedding é registrado em logs ou mensagens de erro (`REQ-PRV-004`).
  - Validação JVM/JNI reproduzível em [`android/jvm-jni-test/run.sh`](../../android/jvm-jni-test/run.sh) (`JAVA_HOME=... android/jvm-jni-test/run.sh`) exercita `classes.jar` do AAR contra `libvultus_ffi` no host com offsets, `limit` reduzido, preservação de cursor, `ByteBuffer` heap rejeitado e `VultusEngine.analyzeFrame`.

---

## 3. Artefato AAR Release, `tract` após LTO, Consumidor e Orçamentos (`AC3`, `AC4`)

- **Versões fixadas (provisórias para o PoC):**
  - `namespace = "com.vultus.sdk"`, `minSdk = 24` (Android 7.0), `compileSdk = 35`, `buildToolsVersion = "35.0.0"`, `ndk = "27.2.12479018"`.
  - Gradle `8.13`, AGP `8.7.3`, Kotlin `2.0.21`, `rust-toolchain` `1.100.1`, `jni` `0.22.5`.
  - **Dependência do consumidor:** apenas `org.jetbrains.kotlin:kotlin-stdlib:2.0.21` (Apache-2.0) além do `vultus-sdk-release.aar`. Sem JNA, sem `onnxruntime`, sem pesos e sem fixtures no AAR.
- **Medições reais do AAR e orçamentos (`REQ-PRF-005`):**

| Componente | Compactado (download AAR) | Descompactado (instalado) | Orçamento (`targets.toml` / `budgets.toml`) | Método de medição |
|---|---:|---:|---:|---|
| `core_android_arm64_v8a` (`libvultus_ffi.so`) | `5 611 798 B` (`5.35 MiB`) | `15 462 312 B` (`14.75 MiB`) | `5.62 MiB` dl / `15.48 MiB` (`16 235 520 B`) inst | Central Directory ZIP + `unzip` em `vultus-sdk-release.aar`; margem `ceil_kib(baseline * 1.05)` |
| `core_android_armeabi_v7a` (`libvultus_ffi.so`) | `4 642 689 B` (`4.43 MiB`) | `9 254 316 B` (`8.83 MiB`) | `4.65 MiB` dl / `9.27 MiB` (`9 717 760 B`) inst | Idem; ELF32 `EM_ARM` (`40`) |
| `bindings_android` (`classes.jar` + manifesto + proguard) | `20 107 B` (`0.02 MiB`) | `21 969 B` (`0.02 MiB`) | `0.03 MiB` (`classes.jar`: `19 701 / 21 143 B`) | Soma das entradas não-JNI do AAR |
| Envelope single-ABI (`arm64-v8a` + bindings) | `5 631 905 B` (`5.37 MiB`) | `15 484 281 B` (`14.77 MiB`) | `30.00 MiB` (`sdk_download_envelope`) | Folga de `24.63 MiB` para modelos/CameraX |
| AAR completo (2 ABIs) | `10 275 782 B` (`9.80 MiB`) | `24 738 597 B` (`23.59 MiB`) | - | Arquivo ZIP `vultus-sdk-release.aar` |

- **Verificação ELF e alcançabilidade de `tract` pós-LTO (`llvm-readelf` + `strings`):**
  - `arm64-v8a`: `ELF64`, `Machine: AArch64`, 4 segmentos `LOAD` alinhados a `0x4000` (16 KB), `DT_NEEDED = [libdl.so, libm.so, libc.so]` (zero `libonnxruntime.so` e zero `libc++_shared.so`).
  - `armeabi-v7a`: `ELF32`, `Machine: ARM`, `DT_NEEDED = [libdl.so, libm.so, libc.so]`.
  - `.dynsym` em ambas as ABIs exporta os 13 símbolos JNI (`Java_com_vultus_sdk_VultusNative_*`) e C ABI (`vultus_*`); marcadores `tract-onnx-0.23.11`, `tract-core-0.23.11`, `tract BlazeFace` e `tract SFace` permanecem presentes no binário após `lto = "fat"` + `strip = "symbols"`.
  - Consumidor mínimo [`android/consumer-sample`](../../android/consumer-sample/build.gradle.kts) compilado contra `vultus-sdk-release.aar` gerando `consumer-sample-release-unsigned.apk` (`classes.dex` `2 046 712 B` + ambas ABIs).
- **Distinção compilação vs. dispositivo físico:** este entregável comprova compilação cruzada `arm64-v8a`/`armeabi-v7a`, empacotamento AAR, inspeção ELF/`llvm-readelf`, alcançabilidade de `tract` pós-LTO e compilação do consumidor mínimo [`android/consumer-sample`](../../android/consumer-sample/build.gradle.kts) no host/CI; execução em hardware físico Android e captura CameraX pertencem às tarefas seguintes (T09).
