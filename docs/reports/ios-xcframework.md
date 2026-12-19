# Relatório de Core Rust, XCFramework e Inferência em iOS (T11)

**Data:** 2026-12-16\
**Escopo:** Spike iOS do PoC ([`REQ-PLT-004`](../requirements/REQUIREMENTS.md)): compilação release (`tract-onnx` `rt-tract`, exclusivamente `BlazeFace`, sem `SFace`, sem `JNI` e sem mocks) para `aarch64-apple-ios` e `aarch64-apple-ios-sim`, empacotamento em `VultusFFI.xcframework`, wrapper Swift [`VultusSDK`](../../ios/Sources/VultusSDK/VultusSDK.swift), link de consumidor Swift nas duas plataformas, execução `XCTest` sem UI no simulador iOS com fixture facial aprovada e modelo verificados por SHA-256, gate `cargo xtask ios` com provas negativas (`--selftest`) e validação de regressão.\
**Referências:** [`ADR-0008`](../adr/0008-licenca-previa-modelos-e-protecao-pesos.md), [`ADR-0009`](../adr/0009-spike-ios-ffi-runtimes-nnapi.md), [`ADR-0010`](../adr/0010-excecao-modelos-yellow-no-poc-interno.md), [`ADR-0011`](../adr/0011-runtime-de-inferencia-poc.md), [`docs/reports/ffi-android.md`](ffi-android.md) e [`docs/specs/frame-pipeline.md`](../specs/frame-pipeline.md).

---

## 1. Ambiente, Ferramentas e Versão Mínima de iOS

- **Versão mínima de iOS adotada para o PoC:** **`iOS 16.0`** (`IPHONEOS_DEPLOYMENT_TARGET=16.0`, alinhada ao `Package.swift` `.iOS(.v16)` e à faixa de hardware `>= 2019` de [`targets.toml`](../requirements/targets.toml), evitando alertas de depreciação do Xcode 27 e garantindo suporte completo a `arm64`/NEON).
- **Ferramentas Apple e Rust verificadas no host:**
  - `Xcode 27.2` (`Build version 27B52`)
  - SDKs: `iphoneos27.2` (`27.2`) e `iphonesimulator27.2` (`27.2`)
  - Runtime de simulador: `iOS 26.4 (26.4.1 - 23E254a) - com.apple.CoreSimulator.SimRuntime.iOS-26-4` (descoberto dinamicamente via `xcrun simctl list devices available -j`, sem UDID fixado no código)
  - Compilador Swift: `Apple Swift version 6.4.2` (`swift-driver 1.168.6`, `clang-2100.4.1.1`)
  - Toolchain Rust: `rustc 1.100.1 (20ddd0171 2026-11-25)` / `cargo 1.100.1` fixada em [`rust-toolchain.toml`](../../rust-toolchain.toml) com targets `aarch64-apple-ios` e `aarch64-apple-ios-sim`

---

## 2. Comandos Reproduzíveis desde Checkout Limpo

Todos os artefatos gerados ficam em diretórios ignorados pelo Git (`/target/`, `/models/cache/`, `/ios/build/`, `/ios/.build/`, `/ios/.swiftpm/`). Nenhuma conta Apple, certificado ou assinatura de distribuição é necessária ou alterada.

```bash
# 1. Instalar targets Rust Apple na toolchain fixada (uma vez por máquina)
rustup target add aarch64-apple-ios aarch64-apple-ios-sim

# 2. Baixar e converter modelo BlazeFace distribuível (Apache-2.0, green) com verificação SHA-256
cargo xtask fetch-models --only blazeface-short-range-tflite
cargo xtask convert-models

# 3. Compilar release (device + simulator), gerar VultusFFI.xcframework,
#    inspecionar Info.plist/Mach-O/símbolos, linkar consumidor Swift nas duas plataformas
#    e executar a suíte XCTest no simulador iOS com fixtures provisionadas externamente
cargo xtask ios

# 4. Executar provas negativas em cópias descartáveis e revalidar o pacote íntegro
cargo xtask ios --selftest

# 5. Inspecionar um XCFramework já gerado (opcional)
cargo xtask ios --inspect-xcframework ios/build/VultusFFI.xcframework
```

### Preparação separada de modelo e fixtures para testes

Nem o `VultusFFI.xcframework` nem o módulo Swift `VultusSDK` contêm pesos de modelos ou imagens. Ao executar `cargo xtask ios`, o `xtask` cria um diretório temporário isolado fora do pacote (`VULTUS_TEST_DIR`, repassado ao test runner via `TEST_RUNNER_VULTUS_TEST_DIR`) contendo:
- `blaze_face_short_range.onnx` (`models/cache/blazeface-short-range-onnx/blaze_face_short_range.onnx`, `425 659 B`, SHA-256 `2d83bf713a7bf67b1d8d65b3d4eb297a4f1029bce51cf0d9f7723046648f10a7`, `green` `Apache-2.0`);
- `id01_a.jpg` (`bench/fixtures/faces/id01_a.jpg`, `400×614`, SHA-256 `06fa9a161953c0a53edb6efa568af36c3a5ef48d41f01ef0b9e8f68bec7127dc`, `public-domain` conforme [`PROVENANCE.toml`](../../bench/fixtures/faces/PROVENANCE.toml));
- `id01_a_400x614_rgb8.bin` (bytes `RGB8` decodificados deterministicamente de `id01_a.jpg`) e `rust_reference.json` (saída de referência gerada pelo `TractBlazeFaceDetector` em Rust sobre as mesmas entradas).

---

## 3. Extensão C ABI, Isolamento de `SFace`/`JNI` e Segurança de Memória

- **Detecção com modelo único (`BlazeFace`):** adicionada a função aditiva [`vultus_engine_create_detector`](../../crates/vultus-ffi/include/vultus_ffi.h) (e [`VultusEngine::load_detector`](../../crates/vultus-ffi/src/engine.rs)) carregando apenas `TractBlazeFaceDetector` (`rt-tract`). Quando criado nesse modo, `vultus_analyze_frame` executa pré-processamento e detecção facial retornando `faces_detected`, `top_bbox_*` e `top_confidence`, com `embedding_len = 0` e `embedding_digest_fnv1a = 0`.
- **Comportamento do construtor antigo no iOS:** todas as assinaturas de [`vultus_ffi.h`](../../crates/vultus-ffi/include/vultus_ffi.h) e o comportamento completo no host e no Android permanecem intactos. Em `target_os = "ios"`, `TractSfaceEmbedder` e `jni_bridge` (`jni = "0.22.5"`) ficam excluídos em tempo de compilação (`cfg(not(target_os = "ios"))`), e `vultus_engine_create` retorna erro tipado `VLT_INFERENCE_FAILED` (`5001`) sem compilar ou referenciar `SFace` — comprovado tanto na inspeção de símbolos/binário quanto em teste XCTest dedicado.
- **Itens `unsafe` e contrato sob `panic = "abort"`:**
  - `vultus-core`, `vultus-infer` e `xtask` permanecem com `unsafe_code = "forbid"`.
  - Em `crates/vultus-ffi/src/c_abi.rs`, `vultus_engine_create_detector` é o único novo item com `#[allow(unsafe_code)]` por item. Como o perfil `release` usa `panic = "abort"`, todas as validações de ponteiro nulo, UTF-8, dimensões, stride e tamanho de plano ocorrem antes de qualquer `CStr::from_ptr` ou `slice::from_raw_parts`.
  - No wrapper Swift [`VultusEngine`](../../ios/Sources/VultusSDK/VultusSDK.swift), o ponteiro opaco `OpaquePointer` é protegido por `NSLock` serializando `analyzeFrame` e `close()`/`deinit`: após `close()`, o ponteiro é zerado antes da liberação via `vultus_engine_destroy` dentro da mesma seção crítica, tornando `close()` idempotente e impedindo uso após liberação ou corrida com destruição concorrente.
  - Em Rust, [`boundary_tests.rs`](../../crates/vultus-ffi/tests/boundary_tests.rs) (`detector_only_c_abi_lifecycle_and_drop_proof`) comprova via `live_engine_count()` (`Drop for VultusEngine`) que `vultus_engine_destroy` libera efetivamente o handle alocado por `vultus_engine_create_detector`.
- **Privacidade (`REQ-PRV-001`, `REQ-PRV-003`, `REQ-PRV-004`):** zero chamadas de rede, zero pesos ou imagens no `XCFramework`, buffers de pixels emprestados apenas durante a chamada síncrona (`Data.withUnsafeBytes` preservando `startIndex`/`endIndex` em fatias com offset) e mensagens de erro sem vazamento de payloads biométricos.

---

## 4. Resultados por Destino, Inspeção Mach-O e Tamanhos

Compilação via `cargo rustc -p vultus-ffi --release --target <triple> --lib --crate-type staticlib` com `lto = "fat"`, `codegen-units = 1`, `opt-level = 3`, `panic = "abort"`, `strip = "symbols"`, `IPHONEOS_DEPLOYMENT_TARGET=16.0`.

| Artefato / Destino | Plataforma Mach-O (`LC_BUILD_VERSION`) | Arch | `minos` | Tamanho (`libvultus_ffi.a`) | Consumidor Swift linkado | Dependências dinâmicas (`otool -L`) |
|---|---|---|---|---:|---:|---|
| `ios-arm64` (`aarch64-apple-ios`) | `IOS` (`2`) | `arm64` | `16.0` | `27 151 352 B` (`25.89 MiB`) | `17 081 016 B` (`16.29 MiB`) | Apenas libs de sistema Apple (`/usr/lib/libSystem.B.dylib`, `Foundation`, `libobjc`, `libswift*`) |
| `ios-arm64-simulator` (`aarch64-apple-ios-sim`) | `IOSSIMULATOR` (`7`) | `arm64` | `16.0` | `26 694 480 B` (`25.46 MiB`) | `16 872 440 B` (`16.09 MiB`) | Apenas libs de sistema Apple (`/usr/lib/libSystem.B.dylib`, `Foundation`, `libobjc`, `libswift*`) |
| `VultusFFI.xcframework` (total) | 2 slices (`XFWK`) | `arm64` | `16.0` | `53 851 967 B` (`51.36 MiB`) | — | Zero `libonnxruntime`, zero `libc++_shared`, zero `JNI`, zero `SFace` |

**Observações sobre medição:**
- Ambas as variantes são `arm64`; portanto, a distinção real entre device e simulator foi validada diretamente nos load commands Mach-O `LC_BUILD_VERSION` (`platform 2` vs `platform 7`) tanto por parser próprio em [`xtask/src/ios.rs`](../../xtask/src/ios.rs) quanto por `otool -l` no archive e `xcrun vtool -show-build` nos binários consumidores linkados.
- `nm -gU --no-llvm-bc` confirmou os 7 símbolos C ABI (`_vultus_ffi_version`, `_vultus_engine_create`, `_vultus_engine_create_detector`, `_vultus_engine_destroy`, `_vultus_preprocess_frame`, `_vultus_analyze_frame`, `_vultus_error_free`) e ausência de `Java_com_vultus_sdk` e `TractSfaceEmbedder`. A varredura binária confirmou presença de `tract BlazeFace` após LTO e ausência de `tract SFace`.

---

## 5. Verificação no Simulador iOS (`AC2`, `AC3`) e Provas Negativas (`AC4`)

Executados `7` casos `XCTest` em [`VultusSDKTests.swift`](../../ios/Tests/VultusSDKTests/VultusSDKTests.swift) no simulador `iPhone 17 Pro Max` (`iOS 26.4`) consumindo o `VultusFFI.xcframework` empacotado, **sem nenhum teste pulado (`0 skipped`, `0 failures`, `1.188 s`)**:

1. **Equivalência Rust vs Swift na mesma entrada (`id01_a.jpg` `400×614`):**
   - Entrada `RGB8` idêntica: `upright = 400×614`, `facesDetected = 1`, `tensorLen = 49152`, `tensorDigestFnv1a` **idêntico bit a bit**, `topConfidence` e `topBbox` (`x, y, w, h` em pixels da imagem em pé) dentro da tolerância `<= 1e-5`, `embeddingLen = 0`.
   - Decodificação JPEG nativa iOS (`ImageIO`/`CGImage` → `BGRA8` pixel format `5`): `facesDetected = 1`, `topConfidence` dentro de `<= 0.02` e `topBbox` dentro de `<= 1.0 px` (desvio medido `<= 0.33 px` devido ao arredondamento YCbCr→RGB entre `ImageIO` e o decodificador JPEG Rust).
2. **Frames sintéticos sem face (`NV12` e `BGRA8`):** `facesDetected = 0`, `tensorDigestFnv1a` exato contra Rust, `embeddingLen = 0`.
3. **Erros de entrada e privacidade:** bytes insuficientes, `yStride` inválido e rotação `45°` retornam `VLT_INVALID_FRAME` (`1001`) sem vazar bytes de pixel na mensagem de erro.
4. **Erros de modelo e construtor legado:** SHA-256 incorreto, modelo ausente e chamada a `vultus_engine_create` no iOS retornam `VLT_INFERENCE_FAILED` (`5001`).
5. **Ciclo de vida, concorrência e liberação:** erro em motor vivo seguido de inferência válida no mesmo handle, proteção contra uso após `close()` e duplo `close()`, concorrência `DispatchQueue` entre `analyzeFrame` e `close()`, e múltiplos ciclos até `deinit`.
6. **Offsets (`Data` fatiado com `startIndex = 17`), 8 orientações (`0/90/180/270` × `mirrored`) e posse de buffer:** digest idêntico ao Rust nas 8 combinações sem alterar `startIndex`/`endIndex`, e mutação imediata do buffer após `analyzeFrame` comprovando não retenção.

**Provas negativas (`cargo xtask ios --selftest`):**
- **N1:** ausência de macOS ou target `aarch64-apple-ios` diagnosticada com instrução acionável.
- **N2:** remoção da variante `ios-arm64-simulator` em cópia descartável reprovada na inspeção.
- **N3:** substituição de `ios-arm64/libvultus_ffi.a` pelo binário de simulador (mantendo `arm64`) detectada por `LC_BUILD_VERSION` (`IOSSIMULATOR (7)` no lugar de `IOS (2)`).
- **N4:** injeção de arquivo `.onnx` dentro de cópia do `XCFramework` reprovada.
- Revalidação do `XCFramework` original íntegro: aprovada.

---

## 6. Limitações Conhecidas e Caminho para T11b

- **Alcance desta etapa:** valida compilação cruzada `arm64` para device e simulador, link do consumidor Swift em ambas as plataformas, inferência `BlazeFace` (`tract`) e wrapper `VultusSDK` no simulador iOS. Não executa em iPhone físico nem utiliza câmera `AVFoundation` ou assinatura Apple (`T11b`).
- **Orçamento de tamanho (`REQ-PRF-005`):** os valores medidos nesta tarefa (`25.89 MiB` / `25.46 MiB` no staticlib antes de dead-stripping do linker; `16.29 MiB` no binário consumidor linkado) ficam registrados aqui sem alterar [`bench/budgets.toml`](../../bench/budgets.toml) ou [`docs/requirements/targets.toml`](../requirements/targets.toml), que estão fora do escopo da T11.
- **Caminho para T11b (demo `AVFoundation` no iPhone físico):**
  1. Capturar `CMSampleBuffer` via `AVCaptureVideoDataOutput` com `kCVPixelFormatType_420YpCbCr8BiPlanarFullRange` (mapeado diretamente para `VultusPixelFormat.nv12` / `.full`, travando `CVPixelBufferLockBaseAddress(..., .readOnly)` durante a chamada síncrona a `analyzeFrame` e desbloqueando em `defer`).
  2. Mapear `AVCaptureConnection.isVideoMirrored` e rotação do sensor para `VultusFrameDescriptor` conforme [`docs/specs/frame-pipeline.md`](../specs/frame-pipeline.md).
  3. Integrar `ios/Package.swift` em um app Xcode mínimo assinado localmente no aparelho físico para medir latência/RSS e validar detecção ao vivo em hardware Apple.
