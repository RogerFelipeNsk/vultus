# Avaliação de Runtime de Inferência — PoC Host (T05b)

**Data:** 2026-12-15  
**Escopo:** Avaliação técnica inicial no host (`REQ-MOD-001`, `REQ-MOD-003`, `REQ-MOD-004`, `REQ-PRF-003`, [ADR-0009](../adr/0009-spike-ios-ffi-runtimes-nnapi.md), [ADR-0010](../adr/0010-excecao-modelos-yellow-no-poc-interno.md)).  
**Dados brutos reproduzíveis:** [`bench/results/T05b/macos-aarch64.json`](../../bench/results/T05b/macos-aarch64.json)

---

## 1. Resumo executivo

Implementamos a camada de inferência [`crates/vultus-infer`](../../crates/vultus-infer/Cargo.toml) atrás das traits `FaceDetector` e `FaceEmbedder` de `vultus-core` (mantido sem dependências de runtime), avaliando na prática **ONNX Runtime** (`rt-ort`) e **Sonos `tract`** (`rt-tract`) sobre os dois modelos do manifesto (`blazeface-short-range` Apache-2.0 convertido deterministicamente para ONNX e `sface-2021dec` `internal-poc`) e todas as 10 fixtures faciais em `bench/fixtures/faces/`.

**Principais achados:**
1. **Correção e consistência comprovadas:** `ort` e `tract` concordam em todas as 10 fixtures com `min_IoU = 0.9997` (limite `>= 0.95`), distância máxima de keypoints `0.041 px` (limite `<= 2.0 px`) e similaridade cosseno mínima entre embeddings `0.999976` (limite `>= 0.999`).
2. **Sanidade 1:1:** usando `vultus_core::template::compare`, todos os 3 pares genuínos superam todos os impostores da identidade com margens de `+0.4741` (`id01`), `+0.4751` (`id02`) e `+0.5524` (`id03`).
3. **Desempenho e footprint no host (Apple M1 Pro):** `tract` (1 thread, Rust puro) superou `ort` mesmo contra `ort` multi-thread: pipeline completo `detect → align → embed` em **`18.14–18.33 ms` (p50)** contra `22.63–23.24 ms` (`ort` default threads) e `37.44–39.22 ms` (`ort` 1 thread), com cold load **`~231 ms`** (soma dos dois modelos) vs **`~1.27–1.51 s`** do `ort`, menor pico de RSS (`194.0–196.6 MB` vs `244.8–251.6 MB`) e binário stripped standalone de **`12.82 MB`** (vs `32.62 MB` de `libonnxruntime.so` oficial Android `arm64-v8a` ou `27.90 MB` da `.dylib` macOS stripped).

---

## 2. Máquina, toolchain e método

| Item | Valor |
|---|---|
| Host / SO / Arch | `macos-aarch64` (Darwin 27.2.0 arm64) |
| CPU | Apple M1 Pro (10 cores físicos / 10 lógicos) |
| Rustc | `rustc 1.100.1 (20ddd0171 2026-11-25)` |
| Perfil de compilação | `release` (`opt-level = 3`, `lto = "fat"`, `codegen-units = 1`, `panic = "abort"`, `strip = "symbols"`) |
| Runtimes medidos | `ort 2.0.0-rc.15` (`load-dynamic`, `api-31`, Microsoft ORT `1.31.1` CPU) e `tract-onnx 0.23.11` (Rust puro CPU) |
| Modelos | `blazeface-short-range-onnx` (`425 659 B`, SHA-256 `2d83bf71...`, derivado de `.tflite` Apache-2.0 via `cargo xtask convert-models`) e `sface-2021dec-onnx` (`38 696 353 B`, SHA-256 `0ba9fbfa...`, `internal-poc`) |
| Protocolo de medição | Processo `bench_worker` isolado por `(runtime, thread_mode)` sob `/usr/bin/time -l` (RSS exato do processo); 20 iterações de aquecimento + `N = 200` iterações alternando as 10 fixtures |

### Pré-processamento, âncoras e alinhamento compartilhados
- **BlazeFace Short-Range (`128×128` RGB NCHW `[-1.0, 1.0]`):** redimensionamento com *letterbox* preservando razão de aspecto; decodificação sobre 896 âncoras oficiais do MediaPipe (`SsdAnchorsCalculatorOptions`, `strides = [8, 16, 16, 16]`, `min_scale = 0.1484375`, `max_scale = 0.75`, `anchor_offset = 0.5`) + *weighted NMS* (`score >= 0.5`, `IoU <= 0.3`), remapeando caixa e 6 keypoints de volta ao sistema de coordenadas do `FrameRef`.
- **Alinhamento `112×112` (Umeyama 2D):** transformação de similaridade estimada em Rust puro (SVD 2×2 fechado) sobre 4 keypoints do BlazeFace (`olho direito`, `olho esquerdo`, `nariz`, `centro da boca`) para o template ArcFace/SFace do OpenCV (`FaceRecognizerSF::alignCrop`: `(38.2946, 51.6963)`, `(73.5318, 51.5014)`, `(56.0252, 71.7366)`, `(56.1396, 92.2848)`), amostragem bilinear em **BGR NCHW `[0.0, 255.0]`** (porque `face_recognition_sface_2021dec.onnx` já executa `Sub(127.5)` e `Mul(0.0078125)` nos dois primeiros nós do grafo).

### Conversão determinística do BlazeFace
`ort` e `tract` não leem `.tflite` nativamente. O comando `cargo xtask convert-models` executa `tflite2onnx==0.4.1` e `onnx==1.23.2` via `uv` com `PYTHONHASHSEED=0`, ordena `graph.initializer` e `graph.value_info` por nome para eliminar não-determinismo de `set` Python, valida com `onnx.checker.check_model` e exige coincidência exata com o `sha256` (`2d83bf713a7bf67b1d8d65b3d4eb297a4f1029bce51cf0d9f7723046648f10a7`) declarado em [`models/manifest.toml`](../../models/manifest.toml). Validado contra o interpretador oficial `ai-edge-litert==2.4.1` em `id01_a.jpg` com divergência máxima de `1.07e-4` (`regressors`) e `1.53e-4` (`classificators`).

---

## 3. Resultados de latência, memória e composição ponta a ponta

Valores da segunda execução registrada em [`macos-aarch64.json`](../../bench/results/T05b/macos-aarch64.json) (`N = 200`, após 20 aquecimentos):

### 3.1 Carga a frio e pico de RSS por processo

| Runtime | Modo de threads | Cold load BlazeFace (ms) | Cold load SFace (ms) | Pico de RSS (MB) |
|---|---|---:|---:|---:|
| `ort` (CPU `1.31.1`) | `1_thread` | 738.15 | 771.34 | 248.7 |
| `ort` (CPU `1.31.1`) | `default_threads` (10 lógicos) | 552.27 | 719.36 | 251.6 |
| `tract` (CPU Rust puro) | `1_thread` *(único sem `multithread-mm`)* | **32.01** | **198.92** | **194.0** |

> Nota: em `ort`, a carga do primeiro modelo inclui o `dlopen` e criação do `Environment` único do processo. Mesmo descontando isso, a carga do SFace em `tract` é ~3.6× mais rápida que em `ort`.

### 3.2 Latência por estágio (`REQ-PRF-003`) e composição `detect → align → embed` (G3)

| Runtime / Threads | Estágio | p50 (ms) | p95 (ms) | p99 (ms) | Média (ms) |
|---|---|---:|---:|---:|---:|
| `ort` (`1_thread`) | `preprocess_blazeface` | 0.160 | 0.176 | 0.193 | 0.159 |
| `ort` (`1_thread`) | `align_umeyama_112` | 0.134 | 0.162 | 0.297 | 0.139 |
| `ort` (`1_thread`) | `blazeface_infer` | 3.606 | 4.176 | 4.775 | 3.649 |
| `ort` (`1_thread`) | `sface_infer` | 34.559 | 37.892 | 40.691 | 34.982 |
| `ort` (`1_thread`) | **`detect → align → embed` (e2e)** | **39.224** | **44.141** | **47.329** | **39.798** |
| `ort` (`default_threads`) | `preprocess_blazeface` | 0.162 | 0.178 | 0.193 | 0.161 |
| `ort` (`default_threads`) | `align_umeyama_112` | 0.134 | 0.146 | 0.172 | 0.137 |
| `ort` (`default_threads`) | `blazeface_infer` | 3.521 | 3.874 | 4.185 | 3.502 |
| `ort` (`default_threads`) | `sface_infer` | 19.034 | 20.885 | 22.456 | 19.231 |
| `ort` (`default_threads`) | **`detect → align → embed` (e2e)** | **23.238** | **26.163** | **35.457** | **23.755** |
| `tract` (`1_thread`) | `preprocess_blazeface` | 0.161 | 0.186 | 0.213 | 0.163 |
| `tract` (`1_thread`) | `align_umeyama_112` | 0.136 | 0.159 | 0.195 | 0.141 |
| `tract` (`1_thread`) | `blazeface_infer` | 2.164 | 3.386 | 9.590 | 2.461 |
| `tract` (`1_thread`) | `sface_infer` | 16.006 | 17.235 | 20.015 | 16.081 |
| `tract` (`1_thread`) | **`detect → align → embed` (e2e)** | **18.140** | **18.791** | **19.456** | **18.232** |

### 3.3 Reprodutibilidade entre duas execuções (`AC6`)

Duas execuções consecutivas de `cargo xtask bench-runtime` produziram exatamente o mesmo esquema JSON (`schema_version = 1`). Variação observada de `p50` entre a 1ª e a 2ª execução:

| Runtime / Threads | Estágio | Run 1 p50 (ms) | Run 2 p50 (ms) | Variação |
|---|---|---:|---:|---:|
| `ort` (`1_thread`) | `blazeface_infer` | 3.662 | 3.606 | -1.52% |
| `ort` (`1_thread`) | `sface_infer` | 33.238 | 34.559 | +3.97% |
| `ort` (`1_thread`) | `e2e_detect_align_embed` | 37.436 | 39.224 | +4.78% |
| `ort` (`default_threads`) | `blazeface_infer` | 3.385 | 3.521 | +4.02% |
| `ort` (`default_threads`) | `sface_infer` | 18.699 | 19.034 | +1.79% |
| `ort` (`default_threads`) | `e2e_detect_align_embed` | 22.630 | 23.238 | +2.68% |
| `tract` (`1_thread`) | `blazeface_infer` | 2.092 | 2.164 | +3.48% |
| `tract` (`1_thread`) | `sface_infer` | 16.852 | 16.006 | -5.02% |
| `tract` (`1_thread`) | `e2e_detect_align_embed` | 18.326 | 18.140 | -1.02% |

---

## 4. Custo de binário (macOS arm64 `release` stripped — `AC7`)

Medido via `size_probe_tract` (`--features rt-tract`) e `size_probe_ort` (`--features rt-ort` com `load-dynamic`) compilados com `lto = "fat"`, `codegen-units = 1`, `opt-level = 3`, `strip = "symbols"`:

| Runtime | Artefato | Tamanho stripped | Observação |
|---|---|---:|---|
| `tract` | `size_probe_tract` | **13 442 816 B (12.82 MB)** | Binário Rust standalone (core + `tract-onnx` + ops ONNX), zero `.dylib` externa |
| `ort` | `size_probe_ort` (wrapper Rust) | 369 296 B (0.35 MB) | Apenas wrapper `ort` + `vultus-infer` com `load-dynamic` |
| `ort` | `libonnxruntime.1.31.1.dylib` | **29 250 640 B (27.90 MB)** | Dylib oficial Microsoft após `strip -x` (bruta oficial: `44 797 256 B` / `42.72 MB`); total combinado **28.25 MB** |

---

## 5. Consistência entre runtimes e sanidade 1:1 (`AC3`, `AC4`)

### 5.1 Consistência `ort` vs `tract` nas 10 fixtures
- **Detecção única + 6 keypoints dentro da caixa:** 10/10 fixtures aprovadas em ambos os runtimes.
- **IoU mínimo das caixas:** `0.9997` (critério `>= 0.95`).
- **Distância máxima entre keypoints:** `0.041 px` (critério `<= 2.0 px`).
- **Cosseno mínimo entre embeddings:** `0.999976` (critério `>= 0.999`).
- **Testes negativos intencionais (`crates/vultus-infer` + `tests/model_eval.rs`):**
  1. Keypoint deslocado para fora da caixa → rejeitado por `check_single_face_with_keypoints_inside`.
  2. Caixa deslocada em 20% → rejeitada por `check_bbox_iou` (`IoU < 0.95`).
  3. Keypoint perturbado em `3.0 px` → rejeitado por `check_keypoints_distance` (`> 2.0 px`).
  4. Canal RGB↔BGR trocado no SFace real → rejeitado por `check_embedding_cosine` (`< 0.999`) em todas as 10 fixtures.
  5. Ordem de keypoints permutada no alinhamento real → rejeitada por `check_1to1_sanity` (genuíno cai abaixo dos impostores).
  6. 1 byte corrompido no modelo em disco → falha em `ort` e `tract` com `InferenceErrorKind::IntegrityCheckFailed` (`AC5`).

### 5.2 Matriz de similaridade 1:1 (`vultus_core::template::compare`)

Resumo por identidade com par genuíno:

| Identidade | Par genuíno | Maior impostor | Margem (`gen - imp`) | Status |
|---|---|---:|---:|---|
| `id01` | 0.6588 | 0.1847 (`id05_a`) | **+0.4741** | ok |
| `id02` | 0.6384 | 0.1633 (`id03_b`) | **+0.4751** | ok |
| `id03` | 0.9007 | 0.3482 (`id06_a`) | **+0.5524** | ok |

Matriz completa 10×10 (cosseno em `[-1, 1]`, ordem das fixtures de [`PROVENANCE.toml`](../../bench/fixtures/faces/PROVENANCE.toml)):

| | `id01_a` | `id01_b` | `id02_a` | `id02_b` | `id03_a` | `id03_b` | `id04_a` | `id05_a` | `id06_a` | `id07_a` |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| `id01_a` | 1.000 | **0.659** | 0.078 | -0.036 | 0.102 | 0.168 | -0.122 | 0.185 | 0.050 | 0.079 |
| `id01_b` | **0.659** | 1.000 | -0.027 | -0.068 | 0.026 | 0.145 | -0.051 | 0.174 | 0.068 | 0.096 |
| `id02_a` | 0.078 | -0.027 | 1.000 | **0.638** | 0.145 | 0.119 | 0.000 | 0.089 | -0.065 | 0.153 |
| `id02_b` | -0.036 | -0.068 | **0.638** | 1.000 | 0.156 | 0.163 | 0.023 | 0.131 | -0.074 | 0.034 |
| `id03_a` | 0.102 | 0.026 | 0.145 | 0.156 | 1.000 | **0.901** | 0.046 | 0.014 | 0.265 | 0.111 |
| `id03_b` | 0.168 | 0.145 | 0.119 | 0.163 | **0.901** | 1.000 | 0.041 | 0.036 | 0.348 | 0.101 |
| `id04_a` | -0.122 | -0.051 | 0.000 | 0.023 | 0.046 | 0.041 | 1.000 | 0.075 | -0.038 | -0.042 |
| `id05_a` | 0.185 | 0.174 | 0.089 | 0.131 | 0.014 | 0.036 | 0.075 | 1.000 | 0.152 | 0.240 |
| `id06_a` | 0.050 | 0.068 | -0.065 | -0.074 | 0.265 | 0.348 | -0.038 | 0.152 | 1.000 | 0.152 |
| `id07_a` | 0.079 | 0.096 | 0.153 | 0.034 | 0.111 | 0.101 | -0.042 | 0.240 | 0.152 | 1.000 |

> Nota: isto valida apenas que o pipeline detecção→alinhamento→embedding faz sentido ponta a ponta; **não** constitui avaliação biométrica (sem FAR/FRR nem definição de limiar operacional, que dependem dos modelos comerciais e da T13).

---

## 6. Análise comparativa dos 4 runtimes (incluindo LiteRT e ncnn para Android 15+ — `AC8`)

Com a descontinuação oficial do NNAPI no Android 15 ([Android NDK Neural Networks guide](https://developer.android.com/ndk/guides/neuralnetworks)), inspecionamos os artefatos oficiais de distribuição para Android de todos os 4 candidatos:

| Critério | **Sonos `tract`** (`0.23.11`) | **ONNX Runtime** (`1.31.1`) | **Google LiteRT** (`2.4.2`) | **Tencent `ncnn`** (`20261020`) |
|---|---|---|---|---|
| **Licença** | `MIT OR Apache-2.0` ([LICENSE-APACHE](https://raw.githubusercontent.com/sonos/tract/main/LICENSE-APACHE)) | `MIT` ([LICENSE](https://raw.githubusercontent.com/microsoft/onnxruntime/main/LICENSE)) | `Apache-2.0` ([LICENSE](https://raw.githubusercontent.com/google-ai-edge/LiteRT/main/LICENSE)) | `BSD-3-Clause` + Zlib ([LICENSE.txt](https://raw.githubusercontent.com/Tencent/ncnn/master/LICENSE.txt)) |
| **Tamanho `arm64-v8a` (artefato oficial)** | ~12.8 MB macOS arm64 standalone (estimativa semelhante em ARM64 Android) | `libonnxruntime.so`: **32.62 MB** (`34 208 680 B`) + JNI `0.12 MB` ([Maven Central AAR](https://repo1.maven.org/maven2/com/microsoft/onnxruntime/onnxruntime-android/1.31.1/onnxruntime-android-1.31.1.aar)) | `libLiteRt.so`: **5.66 MB** (`5 935 696 B`) + `litert-gpu`: **3.26 MB** (`3 415 408 B`) ([Google Maven](https://dl.google.com/dl/android/maven2/com/google/ai/edge/litert/litert/2.4.2/litert-2.4.2.aar)) | CPU `libncnn.so`: **5.72 MB** (`5 994 816 B`); c/ Vulkan: **10.55 MB** (`11 059 264 B`) ([GitHub Release](https://github.com/Tencent/ncnn/releases/tag/20261020)) |
| **Tamanho `armeabi-v7a` (artefato oficial)** | — (Rust puro, sem C++ ABI) | `libonnxruntime.so`: **23.06 MB** (`24 182 012 B`) | `libLiteRt.so`: **3.65 MB** (`3 831 392 B`) + GPU: **2.35 MB** (`2 462 168 B`) | CPU: **3.03 MB** (`3 182 192 B`); c/ Vulkan: **6.87 MB** (`7 205 744 B`) |
| **Delegates Android 15+ (sem NNAPI)** | Apenas CPU NEON/SIMD | XNNPACK (CPU), QNN (Qualcomm NPU via EP adicional), CoreML (iOS) | **Compiled Model API**: XNNPACK (CPU), **GPU (ML Drift: OpenCL/OpenGL/Vulkan)**, **NPU (QNN/Tensor/MediaTek)** ([AI Edge LiteRT](https://ai.google.dev/edge/litert)) | CPU NEON + **Vulkan GPU** (`simplevk`); sem NPU dedicada |
| **Formato de modelo** | ONNX / NNEF | ONNX | `.tflite` / `.task` nativo (BlazeFace nativo sem conversão) | `.param` / `.bin` (exige `pnnx`/`onnx2ncnn`) |
| **Bindings Rust & custo de integração** | Nativos 100% Rust (`tract-onnx`); build simples sem NDK C++ | `ort` (`MIT OR Apache-2.0`), maduro; build Android/iOS requer linkar `libonnxruntime` (32.6 MB sem build minimalista) | Bindings Rust comunitários (`litert`, `edgefirst-tflite`, `tflitec`) ainda imaturos; integração mais segura via Kotlin/Swift ou C API (`CompiledModel`) | Bindings comunitários (`ncnn-rs`, `ncnn-bind`) exigem CMake + `clang`/`bindgen` + `libc++_shared` no Android |

> Nota sobre orçamento (`30 MB` single-ABI em [`targets.toml`](../requirements/targets.toml)): `onnxruntime-android` padrão (`32.62 MB` só em `libonnxruntime.so` `arm64-v8a`) **ultrapassa** o teto provisório de 30 MB antes mesmo de somar modelos, bindings Kotlin e core Rust, exigindo compilação customizada com *minimal build* / poda de operadores caso fosse escolhido para distribuição.

---

## 7. Limitações do experimento no host

1. **Host ≠ dispositivo móvel:** Apple M1 Pro tem largura de banda de memória, cache L2 e unidades SIMD/AMX muito superiores a SoCs Android de entrada/intermediários (`low`/`mid` de `targets.toml`). Latências em ARMv8/ARMv7 móveis reais serão medidas na T08/T09 em aparelho físico (`REQ-MOD-004`).
2. **Apenas CPU no host:** `ort` e `tract` rodaram em CPU; aceleração GPU (`ML Drift`/Vulkan/Metal) e NPU (`QNN`) em Android 15+ não pôde ser medida no macOS.
3. **Sem carga concorrente de câmera/UI:** no aparelho físico, captura CameraX, conversão YUV→RGB (T07) e UI disputam CPU e banda de memória.
4. **Contrato de keypoints:** `vultus_core::model::FaceDetection` ainda não transporta keypoints; `vultus-infer` expôs `DetectedFace` mantendo `vultus-core` intocado. Caso T10 precise dos 6 keypoints diretamente pelo core, será necessário propor extensão compatível em tarefa própria.

---

## 8. Recomendação para o piloto Android

Recomenda-se adotar **`tract` (`tract-onnx`) como runtime padrão embarcado no core Rust para o PoC**, mantendo a **Model Layer (`FaceDetector`, `FaceEmbedder`) intacta** para uma segunda validação em aparelho físico Android 15+ (T08/T09) comparando **`tract` (CPU NEON)** contra **LiteRT** (caso o pipeline completo com modelos definitivos de qualidade/PAD exceda o envelope de CPU no tier `low`/`mid` ou exija GPU/QNN).

**Justificativa objetiva:**
- Dentro do orçamento de `30 MB` (`12.82 MB` stripped vs `32.62 MB` do ORT `arm64-v8a`), sem dependências C++ no build cross-compile Android/iOS, cold load **6× mais rápido** (~231 ms vs ~1.27 s), menor RSS (`194 MB` vs `252 MB`), e latência `e2e` mais baixa em CPU (`18.1 ms` p50 vs `23.2 ms` ORT multi-thread).
- `ort` permanece no repositório atrás da feature opcional `rt-ort` como oráculo de referência/consistência no host.
