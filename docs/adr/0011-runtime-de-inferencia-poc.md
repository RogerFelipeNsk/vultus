# 0011 — Runtime de inferência padrão do PoC e estratégia pós-NNAPI

- **Status:** Aceito
- **Decidido por:** RogerFelipeNsk, 2026-12-15 (Opção A)
- **Data:** 2026-12-15

## Contexto

O `REQ-MOD-001` exige isolamento do motor de inferência atrás de traits no core Rust, o `REQ-MOD-003` exige avaliação de `ONNX Runtime`, `LiteRT`, `ncnn` e `tract` contemplando delegates no Android 15+ após a descontinuação do NNAPI ([ADR-0009](0009-spike-ios-ffi-runtimes-nnapi.md)), e o `REQ-MOD-004` vincula a escolha definitiva de modelos/runtime a benchmarks reproduzíveis em aparelhos físicos.

Na T05b ([relatório de avaliação no host](../reports/runtime-eval-poc.md) e [`macos-aarch64.json`](../../bench/results/T05b/macos-aarch64.json)), implementamos `vultus-infer` atrás de `FaceDetector`/`FaceEmbedder` com `ort 2.0.0-rc.15` (ORT `1.31.1`) e `tract-onnx 0.23.11`, medimos latência, RSS e tamanho de binário em macOS arm64, e auditamos tamanho por ABI e delegates dos artefatos oficiais Android de `LiteRT 2.4.2`, `ncnn 20261020` e `onnxruntime-android 1.31.1`.

## Opções consideradas

### Opção A — `tract` (`tract-onnx`) como runtime padrão do PoC em CPU + reavaliação com `LiteRT` em aparelho físico (T08/T09)
- **Prós:** 100% Rust puro (zero FFI C++ e zero `libc++_shared` no Android/iOS); binário stripped de `12.82 MB` (compatível com o teto provisório de `30 MB` single-ABI em `targets.toml`); cold load de `32 ms` (BlazeFace) + `199 ms` (SFace) vs `552 ms` + `719 ms` do ORT; menor pico de RSS (`194 MB` vs `252 MB`); menor latência ponta a ponta `detect → align → embed` no host (`18.14 ms` p50 em 1 thread vs `23.24 ms` ORT multi-thread / `39.22 ms` ORT 1 thread). Mantém a Model Layer pronta para delegar a `LiteRT` via ponte nativa caso modelos definitivos exijam GPU (`ML Drift`) ou NPU (`QNN`) em dispositivos `low`/`mid`.
- **Contras:** suporta apenas CPU NEON/SIMD no Android (sem delegate GPU/NPU); exigiu conversão determinística do BlazeFace `.tflite` para `.onnx` via `tflite2onnx` (`cargo xtask convert-models`).

### Opção B — ONNX Runtime (`ort` / `libonnxruntime`) como runtime padrão
- **Prós:** ecossistema maduro com suporte a QNN e XNNPACK no Android e CoreML no iOS; lê ONNX diretamente com ampla cobertura de operadores.
- **Contras:** o artefato oficial `onnxruntime-android 1.31.1` (`arm64-v8a`) pesa `32.62 MB` (`libonnxruntime.so`) antes de modelos e código Rust/Kotlin, estourando o orçamento de `30 MB` sem um build customizado podado; maior latência de carga a frio (`~1.27–1.51 s`), maior RSS e latência superior a `tract` em CPU single-thread no host.

### Opção C — `LiteRT` como runtime único imediato via bindings Rust comunitários
- **Prós:** runtime nativo dos modelos MediaPipe (`.tflite` sem conversão), `libLiteRt.so` compacto (`5.66 MB` `arm64-v8a` + `3.26 MB` GPU) e Compiled Model API moderna para GPU/QNN no Android 15+.
- **Contras:** bindings Rust atuais (`litert`, `edgefirst-tflite`, `tflitec`) são comunitários e sem maturidade equivalente a `ort`/`tract` para o core Rust compartilhado Android+iOS; integração nativa direta (`CompiledModel` Kotlin/Swift) aumenta acoplamento de FFI na fase PoC antes de conhecermos o consumo de CPU dos modelos definitivos.

### Opção D — `ncnn` como runtime padrão
- **Prós:** compacto (`5.72 MB` CPU / `10.55 MB` Vulkan em `arm64-v8a`) e bom desempenho em Vulkan GPU.
- **Contras:** exige converter todos os modelos para `.param`/`.bin`, não possui backend para NPUs móveis (QNN) e seus bindings Rust (`ncnn-rs`) dependem de CMake/clang/NDK C++ no build.

## Recomendação

Adotar a **Opção A**: utilizar **`tract`** (`rt-tract`) como runtime padrão embarcado do core Rust no PoC para validação inicial em CPU no Android e iOS, mantendo **`ort`** (`rt-ort`) como referência de consistência no host e reservando **LiteRT** (via `CompiledModel` GPU/QNN na ponte nativa) como caminho prioritário de aceleração se os benchmarks em aparelho físico Android 15+ (T08/T09) mostrarem necessidade além de CPU NEON.

## Consequências

- O core binário segue compacto (`~12.8 MB` stripped no host), sem dependências C++ externas no `vultus-core` nem no `vultus-infer` padrão.
- Todos os modelos usados com `tract` precisam estar em formato ONNX validado contra o artefato original (como `blazeface-short-range-onnx` via `cargo xtask convert-models`).
- A decisão final de runtime para MVP continua sujeita às medições em hardware físico Android das faixas `low`/`mid`/`high` na T08/T09 (`REQ-MOD-004`).

## Requisitos afetados

- `REQ-MOD-001`, `REQ-MOD-003`, `REQ-MOD-004`, `REQ-PRF-003`, `REQ-PRF-005`
