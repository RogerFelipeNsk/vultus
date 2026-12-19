# Relatório Demo Android (`CameraX` + `BlazeFace`) — T09c

**Data:** 2026-12-17\
**Escopo:** Evolução da integração CameraX ([relatório T09a](camerax-android.md)) e da ponte FFI/JNI ([relatório T08](ffi-android.md)) para executar detecção facial local ao vivo no Android (`com.vultus.demo`) via `VultusEngine.loadDetector` (`BlazeFace` ONNX em `tract`), sem `SFace`, sem embeddings, sem gravação e sem rede, validada no host (JUnit 4 + JVM/JNI com fixture `id01_a.jpg`) e no AVD `Vultus_API_35` ARM64 (modo sintético e validação visual em webcam autorizada).\
**Referências:** [`REQ-CAP-002`](../requirements/REQUIREMENTS.md), [`REQ-CAP-009`](../requirements/REQUIREMENTS.md), [`REQ-MOD-007`](../requirements/REQUIREMENTS.md), [`REQ-PRV-001`](../requirements/REQUIREMENTS.md), [`REQ-PRV-003`](../requirements/REQUIREMENTS.md), [`REQ-PRV-004`](../requirements/REQUIREMENTS.md), [`REQ-LEG-005`](../requirements/REQUIREMENTS.md), [`ADR-0004`](../adr/0004-telemetria-zero-por-padrao-opt-in.md), [`ADR-0008`](../adr/0008-licenca-previa-modelos-e-protecao-pesos.md), [`ADR-0009`](../adr/0009-spike-ios-ffi-runtimes-nnapi.md), [`ADR-0011`](../adr/0011-runtime-de-inferencia-poc.md), [`docs/specs/frame-pipeline.md`](../specs/frame-pipeline.md) e o relatório local da câmera iOS (não versionado).\
**Limitação explícita:** Nenhuma medição neste relatório foi feita em hardware físico Android (**T09b** permanece **PENDENTE**). FPS e latências do emulador `Vultus_API_35` refletem execução virtualizada em host macOS e não representam desempenho de aparelho físico.

---

## 1. Ambiente, Versões e Provisionamento

| Componente | Versão / Configuração | Observações |
|---|---|---|
| Rust toolchain | `1.100.1` (`aarch64-linux-android`, `armv7-linux-androideabi`, `aarch64-apple-darwin`) | Fixada em `rust-toolchain.toml` |
| JDK / Kotlin / Gradle / AGP | JDK `21` (`21.0.4-tem`), Kotlin `2.0.21`, Gradle `8.13`, AGP `8.7.3` | Bytecode JVM `17` |
| Android SDK / Build Tools / NDK | `compileSdk = 35`, `targetSdk = 35`, `minSdk = 24`, Build Tools `35.0.0`, NDK `27.2.12479018` | Sem novas dependências Maven/Cargo |
| AVD verificado | `Vultus_API_35` (`Android 15`, API `35`, `arm64-v8a`, modelo `Android SDK built for arm64`) | Sem serial nem índice fixo no código |
| Modelo BlazeFace | `blaze_face_short_range.onnx` (`425 659 B`, `Apache-2.0`, `green`) | SHA-256 `2d83bf713a7bf67b1d8d65b3d4eb297a4f1029bce51cf0d9f7723046648f10a7` |

### Comandos reproduzíveis desde checkout limpo

```bash
# 1. Baixar e converter o modelo BlazeFace aprovado (se models/cache/ estiver vazio)
cargo xtask fetch-models --only blazeface-short-range-tflite
cargo xtask convert-models

# 2. Provisionar cópia local verificada por SHA-256 (fora do Git e fora do AAR)
bash android/scripts/provision-model.sh

# 3. Gerar AAR release e validar símbolos/ELF/orçamentos/selftest
ANDROID_HOME="$HOME/Library/Android/sdk" JAVA_HOME="$HOME/.sdkman/candidates/java/21.0.4-tem" cargo xtask android
ANDROID_HOME="$HOME/Library/Android/sdk" JAVA_HOME="$HOME/.sdkman/candidates/java/21.0.4-tem" cargo xtask android --selftest

# 4. Executar provas JVM/JNI no host (com fixture id01_a.jpg externa)
JAVA_HOME="$HOME/.sdkman/candidates/java/21.0.4-tem" bash android/jvm-jni-test/run.sh

# 5. Executar testes unitários, lint e empacotamento APK debug da demo
ANDROID_HOME="$HOME/Library/Android/sdk" JAVA_HOME="$HOME/.sdkman/candidates/java/21.0.4-tem" gradle -p android :demo:testDebugUnitTest :demo:lintDebug :demo:assembleDebug --no-daemon

# 6. Alternar AVD Vultus_API_35 (listagem, modo sintético e webcam frontal opcional)
bash android/scripts/avd-webcam.sh list
bash android/scripts/avd-webcam.sh synthetic
bash android/scripts/avd-webcam.sh webcam <webcamN>
```

---

## 2. Ponte JNI Aditiva, Isolamento `unsafe` e Higiene de Artefatos (`AC1`)

- **API Kotlin e JNI aditiva:**
  - [`VultusEngine.loadDetector`](../../android/vultus-sdk/src/main/kotlin/com/vultus/sdk/VultusSdk.kt) e [`VultusNative.nativeCreateDetectorEngine`](../../android/vultus-sdk/src/main/kotlin/com/vultus/sdk/VultusModels.kt) reutilizam `ENGINE_REGISTRY`, `analyzeFrame`, `analyzeFrameBytes` e `close()` idempotente sem carregar `SFace` nem extrair embeddings (`embedding = null`, `embeddingDigestFnv1a = 0`).
  - [`Java_com_vultus_sdk_VultusNative_nativeCreateDetectorEngine`](../../crates/vultus-ffi/src/jni_bridge.rs) chama `VultusEngine::load_detector` e compartilha o helper privado `register_engine`. É o único novo item com `#[allow(unsafe_code)]` (exigência de assinatura FFI `extern "system"` / `#[unsafe(no_mangle)]`), sem blocos `unsafe {}` internos.
  - `VultusEngine.load`, `VultusSdk.preprocessFrame`, `:consumer-sample` (T08) e a C ABI / iOS (T11) permanecem intactos.
  - [`xtask/src/android.rs`](../../xtask/src/android.rs) verifica `Java_com_vultus_sdk_VultusNative_nativeCreateDetectorEngine` e `vultus_engine_create_detector` na tabela `.dynsym` de `arm64-v8a` e `armeabi-v7a`.
- **Inspeção de AAR e APK e build incremental:**
  - `vultus-sdk-release.aar`: `10` entradas, `classes.jar` (`21 359 B`), `jni/arm64-v8a/libvultus_ffi.so` (`15 464 576 B`), `jni/armeabi-v7a/libvultus_ffi.so` (`9 255 756 B`), **zero pesos `.onnx`/`.tflite`** e **zero fixtures**.
  - `demo-debug.apk`: permissão exclusiva `android.permission.CAMERA` (sem `INTERNET`, sem `RECORD_AUDIO`), `assets/blaze_face_short_range.onnx` (`425 659 B`), `res/drawable-nodpi-v4/vultus_logo.png` (`244 509 B`) e **zero `id01_a.jpg`**.
  - A task Gradle `syncProvisionedModel` em [`android/demo/build.gradle.kts`](../../android/demo/build.gradle.kts) limpa qualquer cópia prévia antes de validar o arquivo em `android/demo/ProvisionedModels/` (ignorado no `.gitignore`). Testado em build incremental: (1) remover a origem remove o `.onnx` do APK e o app abre em `MODEL_ERROR`; (2) adulterar `1` byte reprova o build com `SHA-256 divergente` e mantém a pasta de saída limpa.
  - Avisos da licença `Apache-2.0` e limites do Model Card BlazeFace registrados em [`THIRD_PARTY_NOTICES.md`](../../android/demo/THIRD_PARTY_NOTICES.md) e acessíveis no diálogo **Avisos e privacidade** da `MainActivity`.

---

## 3. CameraX, Geometria, Interface Vultus e Métricas (`AC2`, `AC3`, `AC4`)

- **Pipeline CameraX e recorte `ViewPort`:**
  - [`MainActivity.kt`](../../android/demo/src/main/kotlin/com/vultus/demo/MainActivity.kt) usa `PreviewView` (`ScaleType.FILL_CENTER`, `aspectFill`) e `ImageAnalysis` (`STRATEGY_KEEP_ONLY_LATEST`, `OUTPUT_IMAGE_FORMAT_YUV_420_888`) agrupados em `UseCaseGroup` com `previewView.viewPort` em executor dedicado fora da UI.
  - [`ImageProxyFrameExtractor.kt`](../../android/demo/src/main/kotlin/com/vultus/demo/camera/ImageProxyFrameExtractor.kt) preserva ordem `Y/U/V`, `position/limit`, `rowStride/pixelStride`, `timestamp`, `rotationDegrees`, `YuvRange.FULL` e `mirrored = false`, e normaliza qualquer `cropRect` ímpar gerado pelo `ViewPort` via [`PreviewGeometry.alignCropForYuv420`](../../android/demo/src/main/kotlin/com/vultus/demo/PreviewGeometry.kt) para fronteiras pares YUV 4:2:0 sem abortar a sessão, guardando o recorte original do `ViewPort` em `previewCropRect` para alinhamento exato do overlay.
  - [`CaptureSessionController.kt`](../../android/demo/src/main/kotlin/com/vultus/demo/CaptureSessionController.kt) executa no máximo `1` inferência em voo (`inFlight`), fecha `imageProxy` exatamente uma vez em `finally`, descarta callbacks de sessão antiga, limpa `topBox` quando `facesDetected == 0`, em erro e ao parar, e retoma sessão limpa após rotação de configuração sem reabrir câmera automaticamente após ida ao segundo plano.
- **Interface Vultus e privacidade:**
  - Fundo escuro (`#0A0F1C`), cartões `#141C2E`, logo transparente copiada de `assets/` (`vultus_logo.png`), prévia em destaque com [`FaceOverlayView.kt`](../../android/demo/src/main/kotlin/com/vultus/demo/ui/FaceOverlayView.kt), botões **Iniciar detecção** / **Parar** (`>= 48dp`), botão de avisos, `ScrollView` com `WindowInsetsCompat` no container rolável para barras do sistema/recorte e suporte a fontes ampliadas, e rótulos TalkBack (`contentDescription`, `ACCESSIBILITY_LIVE_REGION_POLITE`).
  - Permissão solicitada apenas após toque explícito; zero rede, áudio, telemetria, gravação ou logs biométricos.
- **Métricas por sessão (`SessionMetricsCollector`):**
  - Latência medida por `System.nanoTime()` exclusivamente ao redor de `engine.analyzeFrame` (diferenciada do pré-processamento da T09a), descartando `30` sucessos de aquecimento e medindo os `300` seguintes com `p50/p95/p99` pelo posto mais próximo, FPS processado, resolução upright, erros e apenas descartes observáveis (`IgnoredBusy`), com atualização visual limitada (`200 ms`) e `reset()` ao reiniciar sessão.

---

## 4. Provas Automatizadas, Mutações Descartáveis e Validação no AVD (`AC5`, `AC6`)

- **Testes unitários `:demo:testDebugUnitTest` (`14` testes, `0` falhas):**
  - `PreviewGeometryTest`: referência independente, rosto fora do centro, proporções `9:16` / `16:9` / `1:1`, `cropRect` ímpar de `ViewPort` alinhado para YUV 4:2:0 e todas as `4` rotações (`0/90/180/270`) com espelho único.
  - `SessionMetricsCollectorTest`: `30` aquecimento + `1..300 ms` → `p50 = 150.0 / p95 = 285.0 / p99 = 297.0 ms`, erros/descartes isolados, FPS e `reset()`.
  - `ModelVerifierTest`: arquivo ausente, tamanho inválido, SHA-256 adulterado e SHA-256 válido.
  - `VultusFrameAdapterTest` e `CaptureSessionControllerTest`: contratos T09a, `MODEL_ERROR`, limpeza de caixa, recuperação após erro e retomada após rotação.
- **Testes integrados JVM/JNI (`bash android/jvm-jni-test/run.sh`):**
  - `VultusJniHostTest`: `VultusEngine.loadDetector` válido, arquivo ausente, SHA-256 inválido, ONNX corrompido, erro seguido de sucesso, `close()` idempotente, chamada pós-`close()` e concorrência multi-thread `analyzeFrame` vs `close()`.
  - `DemoAdapterJniTest`: fixture externa [`id01_a.jpg`](../../bench/fixtures/faces/id01_a.jpg) via `VultusFrameAdapter(EngineFrameAnalyzer)` → Kotlin → JNI → Rust (`facesDetected = 1`, `topConfidence = 0.98158735`, `embedding = null`, equivalência com referência compacta `I420`, recorte `ViewPort` ímpar normalizado, frame sem face, padding de stride e limite curto de `1` byte).
- **Mutações em cópia descartável (executadas em diretório temporário):**
  1. Remoção do espelhamento horizontal em `PreviewGeometry.kt`: reprovou em `PreviewGeometryTest` (`2` falhas de alinhamento esperado).
  2. Troca `U ↔ V` em `VultusFrameAdapter.kt`: reprovou em `DemoAdapterJniTest` (`padded 4x2 YUV_420_888 must match compact I420 reference`).
  - Reexecução na versão íntegra: `100%` aprovada.
- **Execução no AVD `Vultus_API_35` ARM64:**
  - **Modo sintético (`-camera-front emulated -camera-back none -noaudio`):**
    - Abertura em `Aguardando ação`, negação de permissão → `Permissão negada` → concessão explícita → `Detecção ativa`.
    - Série `30` aquecimento + `300` amostras concluída: `p50 = 3.80 ms`, `p95 = 5.75 ms`, `p99 = 9.22 ms`, `FPS proc. = 29.3`, resolução `480x432`, `Faces = 0`, `Erros / Descartes = 0 / 0`, `Total aceitos = 351` na leitura da tela, `Total PSS = 71.9 MB` (emulador).
    - Retomada automática após rotação `0° ↔ 90°` e liberação imediata ao tocar **Parar** (`Active Camera Clients: []`), sem dados biométricos no `logcat`.
  - **Modo webcam autorizada (`-camera-front webcam0 -camera-back none -noaudio`, após `QUESTION`/`ANSWER`):**
    - `Camera ID: 10` (`Facing: Front`) ativa com `com.vultus.demo`. Nenhuma tela, vídeo ou frame real gravado.
    - Confirmação visual do usuário (`MSG-007`): caixa acompanha o rosto, desaparece ao sair do quadro e retorna após **Parar** / **Iniciar detecção** (sem valores numéricos de FPS/latência coletados na webcam real).
    - Captura encerrada, `Active Camera Clients: []` confirmado e modo sintético restaurado no `Vultus_API_35`.

| Alvo | Condição | Warmup / N | `p50 / p95 / p99` (ms) | FPS / Resolução | Status |
|---|---|---|---|---|---|
| AVD `Vultus_API_35` (`arm64-v8a`) | Câmera sintética (`emulated`) | `30 / 300` | `3.80 / 5.75 / 9.22` | `29.3` / `480x432` | Medido em emulador (não físico) |
| AVD `Vultus_API_35` (`arm64-v8a`) | Webcam frontal (`webcam0`) | — | — | — | Confirmação visual funcional (sem captura salva) |
| Dispositivo físico Android (**T09b**) | Câmera frontal física | `30 / 300` | `PENDENTE` | `PENDENTE` | **PENDENTE (T09b)** |
