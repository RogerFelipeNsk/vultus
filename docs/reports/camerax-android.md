# Relatório CameraX Android e Roteiro T09b (T09a)

**Data:** 2026-12-16
**Escopo da T09a:** Implementação do módulo aplicativo Android `:demo` (`android/demo/`, `applicationId = "com.vultus.demo"`), integração CameraX (`PreviewView` + `ImageAnalysis` `YUV_420_888`) encaminhando frames ao núcleo Rust via `vultus-sdk-release.aar`, provas executáveis no host (JUnit 4 + teste integrado JNI contra o AAR e `libvultus_ffi` da T08) e preparação do roteiro para dispositivo físico (**T09b**).
**Limitação explícita:** Nenhuma medição neste documento foi executada em hardware físico Android; a validação em dispositivo físico e a conclusão da tarefa mãe T09 ficam para a **T09b**. Os resultados físicos permanecem **PENDENTES**.

---

## 1. Ambiente, versões e dependências fixadas

| Componente | Versão / Configuração | Licença | Observações |
|---|---|---|---|
| Rust toolchain | `1.100.1` (`aarch64-linux-android`, `armv7-linux-androideabi`, host) | - | Fixada em `rust-toolchain.toml` |
| JDK / Bytecode | JDK `21` (via `JAVA_HOME`), bytecode Java/Kotlin `17` | - | Sem caminhos pessoais no repositório |
| Gradle / AGP / Kotlin | Gradle `8.13`, AGP `8.7.3`, Kotlin `2.0.21` | Apache-2.0 | Compatível com SDK `35` |
| Android SDK / Build Tools / NDK | `compileSdk = 35`, `targetSdk = 35`, `minSdk = 24`, Build Tools `35.0.0`, NDK `27.2.12479018` | - | Provisório para PoC (`REQ-PLT-003`) |
| `vultus-sdk-release.aar` | Módulo local `:vultus-sdk` (`com.vultus.sdk`, `core + tract`) | Proprietária | Consumido via `files(...)` |
| `androidx.camera:camera-{core,camera2,lifecycle,view}` | `1.5.3` | Apache-2.0 | `minCompileSdk = 35` |
| `androidx.activity:activity-ktx` | `1.10.1` | Apache-2.0 | `ActivityResultContracts.RequestPermission` |
| `androidx.core:core-ktx` | `1.15.0` | Apache-2.0 | `ContextCompat` |
| `androidx.lifecycle:lifecycle-runtime-ktx` | `2.8.7` | Apache-2.0 | Ciclo de vida |
| `junit:junit` (`testImplementation`) | `4.13.2` | EPL-1.0 | Testes unitários JVM |

---

## 2. Sequência de build a partir de estado limpo (`AC1`)

Em [`android/settings.gradle.kts`](../../android/settings.gradle.kts), os módulos consumidores `:consumer-sample` e `:demo` só são incluídos quando `android/vultus-sdk/build/outputs/aar/vultus-sdk-release.aar` já existe ou quando uma task do respectivo módulo é solicitada explicitamente. Isso garante que `cargo xtask android` consiga gerar o AAR antes de configurar `:demo` em um checkout limpo:

```bash
ANDROID_HOME="$HOME/Library/Android/sdk" JAVA_HOME="$HOME/.sdkman/candidates/java/21.0.4-tem" cargo xtask android
ANDROID_HOME="$HOME/Library/Android/sdk" JAVA_HOME="$HOME/.sdkman/candidates/java/21.0.4-tem" cargo xtask android --selftest
ANDROID_HOME="$HOME/Library/Android/sdk" JAVA_HOME="$HOME/.sdkman/candidates/java/21.0.4-tem" gradle -p android :demo:testDebugUnitTest :demo:lintDebug :demo:assembleDebug --no-daemon
JAVA_HOME="$HOME/.sdkman/candidates/java/21.0.4-tem" bash android/jvm-jni-test/run.sh
cargo xtask ci
```

---

## 3. Arquitetura, contrato de frames e privacidade (`AC2`, `AC3`)

- **Separação entre extração e lógica testável:**
  - [`ImageProxyFrameExtractor.kt`](../../android/demo/src/main/kotlin/com/vultus/demo/camera/ImageProxyFrameExtractor.kt): leitura fina de `ImageProxy` (`format`, `width`, `height`, `cropRect`, `rotationDegrees`, `timestamp` e planos na ordem `Y`, `U`, `V`) para `RawCameraFrame`.
  - [`VultusFrameAdapter.kt`](../../android/demo/src/main/kotlin/com/vultus/demo/VultusFrameAdapter.kt): adaptador Kotlin puro (sem dependências `android.*`) compartilhado entre a `MainActivity`, os testes JUnit 4 e o teste integrado JNI no host.
  - [`CaptureSessionController.kt`](../../android/demo/src/main/kotlin/com/vultus/demo/CaptureSessionController.kt): máquina de estados (`AWAITING_ACTION`, `STARTING`, `ACTIVE`, `STOPPED`, `PERMISSION_DENIED`, `CAMERA_UNAVAILABLE`, `ANALYSIS_ERROR`), proteção contra loop de permissão, proteção contra callbacks atrasados após parada/pausa (`bindToken` + `sessionId`), throttle visual (`200 ms`), janela de latência (`p50`/`p95` com relógio monotônico `System.nanoTime()`) e bloco `finally` único compartilhado (`analyzeCloseable`) que fecha o recurso exatamente uma vez mesmo em erro de extração ou falha do adaptador.
  - [`MainActivity.kt`](../../android/demo/src/main/kotlin/com/vultus/demo/MainActivity.kt): `PreviewView` + `Preview` + `ImageAnalysis` (`STRATEGY_KEEP_ONLY_LATEST`, `OUTPUT_IMAGE_FORMAT_YUV_420_888`, executor single-thread dedicado fora da UI), textos em português, explicação neutra quanto à base legal (`REQ-PRV-007`), controles acessíveis (`contentDescription`, alvos `>= 48dp`, `accessibilityLiveRegion`), parada e retomada sem loop, liberação explícita (`clearAnalyzer()`, `unbindAll()`, `shutdownNow()`) e sem alegações de identidade, qualidade ou prova de vida (`REQ-LEG-005`).

- **Contrato de frames encaminhado ao Rust (`VultusSdk.preprocessFrame`):**
  - **Ordem e strides:** planos passados em `Y`, `U`, `V`, validando `y.pixelStride == 1` e preservando `position`, `limit`, `rowStride`, `uPixelStride` e `vPixelStride` independentes sem rebobinar (`rewind`/`flip`).
  - **Faixa YUV (`YuvRange.FULL`):** encaminha `YuvRange.FULL` conforme o padrão documentado para Camera2/CameraX (`docs/specs/frame-pipeline.md` §3.1). **Hipótese a conferir na T09b:** confirmar em dispositivo físico que a câmera frontal entrega faixa cheia `[0, 255]` sem desvios de driver OEM.
  - **Timestamp e transformação:** `timestampNs` recebe `imageProxy.imageInfo.timestamp` em nanossegundos monotônicos; `rotation` recebe `imageProxy.imageInfo.rotationDegrees` (`0/90/180/270`); `mirrored = false` porque `ImageAnalysis` entrega os pixels do sensor sem espelhamento mesmo na câmera frontal (apenas `PreviewView` espelha a prévia visual, evitando espelhamento duplo).
  - **Casos explícitos de rejeição e `cropRect`:**
    - Formato inesperado (`!= YUV_420_888`) e contagem de planos `!= 3`: recusa tipada (`UNSUPPORTED_FORMAT` / `INVALID_PLANE_COUNT`).
    - Buffer não direto (`!isDirect`): recusa tipada (`NON_DIRECT_BUFFER`) sem copiar nem vazar.
    - `cropRect` completo `(0, 0, width, height)`: passa os `ByteBuffer`s diretamente sem cópia nem visão auxiliar.
    - `cropRect` parcial com coordenadas e dimensões pares dentro do frame: cria visões `.duplicate()` zero-copy relativas à `position()` original de cada plano (sem mutar os cursores originais) e valida `limit` suficiente; se o `cropRect` for ímpar, fora dos limites ou se o `limit` for insuficiente, recusa com `INVALID_CROP_RECT` ou `BUFFER_TOO_SHORT_FOR_CROP`.
  - **Privacidade (`REQ-PRV-001`, `REQ-PRV-003`, `REQ-PRV-004`):** sem permissão `INTERNET`, sem gravação em disco (`allowBackup=false`, `dataExtractionRules` excluindo backup/transferência), sem retenção de `ByteBuffer` após `finally { imageProxy.close() }`, e sem logs de pixels, hashes de frames reais, embeddings ou identificadores de aparelho.

---

## 4. Provas executáveis no host (`AC4`, `AC5`)

- **APK gerado:** `android/demo/build/outputs/apk/debug/demo-debug.apk`
  - Manifesto e `aapt2`: `package='com.vultus.demo'`, `minSdkVersion:'24'`, `targetSdkVersion:'35'`, `compileSdkVersion:'35'`, `launchable-activity='com.vultus.demo.MainActivity'`, `uses-permission='android.permission.CAMERA'`, sem `INTERNET`, `uses-feature-not-required` para `camera`/`camera.front`/`camera.any`.
  - DEX e binários nativos: classes `com.vultus.sdk.*` e `com.vultus.demo.*` presentes; `lib/arm64-v8a/libvultus_ffi.so` e `lib/armeabi-v7a/libvultus_ffi.so` presentes; zero `.onnx`/`.tflite`/`.ort`/`.param`, fixtures ou caminhos pessoais.
- **Testes executados no host (com o mesmo adaptador `VultusFrameAdapter` e controlador `CaptureSessionController` usados na `MainActivity`):**
  - `:demo:testDebugUnitTest` (JUnit 4 contra referência independente pura em Kotlin): cobre fixture assimétrica `4×2` com prefixo/padding/limit, `pixelStride = 1` e `2` sem padding final, rotações `0/90/180/270` distinguindo `0°` vs `180°` e `90°` vs `270°`, `cropRect` parcial relativo à posição original com limite curto de 1 byte, rejeições tipadas, proteção contra loop de permissão e callbacks atrasados após parada/pausa, e fechamento único no `finally` compartilhado inclusive em falha de extração.
  - `android/jvm-jni-test/run.sh` (`DemoAdapterJniTest` compilando `VultusFrameAdapter.kt` e `CaptureSessionController.kt` reais contra `classes.jar` do `vultus-sdk-release.aar` e `libvultus_ffi` real da T08): comprova equivalência bit-a-bit com referência compacta `I420`, todas as 4 rotações, `mirrored = false` vs `true`, `cropRect` parcial com `position > 0` e `pixelStride = 2` (incluindo falha por limite curto de 1 byte), erro de stride vindo do core Rust, erro de extração no mesmo `finally` com `closeCount == 1`, contagem inalterada em erro e recuperação no frame válido seguinte.
  - **Falhas deliberadas em cópia descartável:** (1) troca `U↔V` em `VultusFrameAdapter.kt` reprovou em `DemoAdapterJniTest` e `VultusFrameAdapterTest`; (2) remoção de `close()` no caminho de erro em `CaptureSessionController.kt` reprovou em `DemoAdapterJniTest` e `CaptureSessionControllerTest`. Ambos passaram novamente na versão íntegra.

---

## 5. Nota sobre avaliação de runtime (`ADR-0011`)

Conforme o [`ADR-0011`](../adr/0011-runtime-de-inferencia-poc.md), a adoção atual de `tract` em CPU NEON é uma escolha provisória para o PoC. Esta entrega **não** executa inferência neural (`BlazeFace`/`SFace`) nem mede desempenho em aparelho físico Android; portanto, a decisão definitiva entre manter `tract` em CPU ou delegar inferência para GPU/NPU via `LiteRT` (`CompiledModel`) continua dependente das medições de inferência completa em dispositivos físicos das faixas `low`/`mid`/`high` nas tarefas **T09b** e **T10** (`REQ-MOD-004`).

---

## 6. Roteiro preparado para T09b — Validação em aparelho físico Android (`AC6`)

> **ESTADO DOS RESULTADOS FÍSICOS: PENDENTES (T09b).**
> **Escopo:** pré-processamento CameraX → `VultusSdk.preprocessFrame` (`frame_convert`). Não avalia decisão biométrica, enrollment, verificação 1:1, qualidade facial ou liveness.

### 6.1 Pré-condições e instalação via `adb`

1. Conectar o dispositivo Android com Depuração USB autorizada e identificar o serial exato:
   ```bash
   ADB="$HOME/Library/Android/sdk/platform-tools/adb"
   "$ADB" devices -l
   export VULTUS_ADB_SERIAL="<SERIAL_DO_APARELHO>"
   ```
2. Garantir APK debug atualizado no host (gerando AAR antes se limpo):
   ```bash
   ANDROID_HOME="$HOME/Library/Android/sdk" JAVA_HOME="$HOME/.sdkman/candidates/java/21.0.4-tem" cargo xtask android
   ANDROID_HOME="$HOME/Library/Android/sdk" JAVA_HOME="$HOME/.sdkman/candidates/java/21.0.4-tem" gradle -p android :demo:assembleDebug --no-daemon
   ```
3. Instalar no dispositivo selecionado e registrar dados do hardware:
   ```bash
   "$ADB" -s "$VULTUS_ADB_SERIAL" install -r android/demo/build/outputs/apk/debug/demo-debug.apk
   "$ADB" -s "$VULTUS_ADB_SERIAL" shell getprop ro.product.model
   "$ADB" -s "$VULTUS_ADB_SERIAL" shell getprop ro.build.version.release
   "$ADB" -s "$VULTUS_ADB_SERIAL" shell getprop ro.product.cpu.abilist
   ```

### 6.2 Cenários funcionais obrigatórios na T09b

1. **Explicação e abertura inicial:** abrir o app e confirmar que permanece em `Aguardando ação` sem abrir diálogo de permissão automaticamente e sem alegar identidade, qualidade ou prova de vida.
2. **Negação e recuperação de permissão:**
   - Tocar em **Iniciar captura** e negar a permissão `CAMERA` na primeira vez → verificar estado `Permissão negada` e retomada explícita pelo usuário.
   - Negar permanentemente ("Não perguntar novamente") → verificar transição para orientação de **Abrir configurações do app** sem entrar em loop de solicitação.
   - Liberar a permissão nas configurações, retornar ao app e tocar para iniciar → verificar captura ativa.
3. **Início e parada explícita:** iniciar captura, confirmar prévia frontal espelhada visualmente, contagem crescente de frames aceitos, dimensões upright e latência local em ms; tocar em **Parar captura** e confirmar liberação imediata da câmera e parada da contagem.
4. **Rotações (`0° / 90° / 180° / 270°`):** alternar orientação do aparelho (com rotação de tela liberada) e verificar atualização das dimensões upright (`W×H` vs `H×W`), ausência de vínculos duplicados e continuidade da contagem.
5. **Pausa e retomada:** enviar o app para segundo plano (`HOME`) durante captura ativa, aguardar 2 s, retornar e retomar captura → confirmar ausência de atualizações tardias da sessão anterior e ausência de reabertura automática indevida.
6. **Conferência de `YuvRange.FULL` e orientação real:** inspecionar visualmente e via cenário controlado (T09b/T10) se não há inversão horizontal dupla ou distorção de faixa de cor na câmera física selecionada.

### 6.3 Coleta de métricas e condições em sessão contínua

Use um aparelho arm64-v8a ou armeabi-v7a. As bibliotecas auxiliares x86 do APK não incluem o core Vultus.

**Preparação da T09b antes de medir.** A demo atual mostra p50 e p95 em uma janela móvel de até 256 frames. Para coletar a série abaixo, instrumente uma variante local de teste com contadores zerados por sessão. Guarde em memória apenas as durações dos 300 sucessos após o aquecimento, conte os erros separadamente e exiba o resumo ao concluir. Ordene as durações e leia as posições 150, 285 e 297 (base 1) para p50, p95 e p99 pelo método do posto mais próximo. Descarte a série ao parar. Valide com uma sequência sintética de 1 a 300 ms antes de usar a câmera.

- **Protocolo de amostragem:**
  - **Aquecimento:** descartar os primeiros **`30` frames** após estabilização da câmera.
  - **Amostras medidas:** **`N = 300` frames** contínuos com iluminação ambiente estável.
  - **Relógio:** `System.nanoTime()` (monotônico) exclusivamente ao redor da chamada síncrona `VultusSdk.preprocessFrame`, reportando `p50`, `p95` e `p99` (em ms), resolução efetiva entregue pelo `ImageAnalysis`, contagem de frames aceitos e contagem de erros.
- **Memória e condições térmicas (antes e ao fim da sessão contínua):**
  ```bash
  "$ADB" -s "$VULTUS_ADB_SERIAL" shell dumpsys meminfo com.vultus.demo
  "$ADB" -s "$VULTUS_ADB_SERIAL" shell dumpsys thermalservice
  "$ADB" -s "$VULTUS_ADB_SERIAL" shell dumpsys battery | grep -E "temperature|level|status"
  ```
- **Tabela de registro (T09b — preencher após execução física):**

| Dispositivo (`modelo / Android / ABI`) | Resolução | Warmup / N | Aceitos / Erros | `p50` (ms) | `p95` (ms) | `p99` (ms) | RSS / Total PSS (MB) | Térmica / Bateria | Status |
|---|---|---|---|---:|---:|---:|---|---|---|
| `TBD (T09b)` | `TBD` | `30 / 300` | `TBD` | `PENDENTE` | `PENDENTE` | `PENDENTE` | `PENDENTE` | `PENDENTE` | **PENDENTE** |

### 6.4 Limpeza e encerramento após o teste físico

```bash
"$ADB" -s "$VULTUS_ADB_SERIAL" shell am force-stop com.vultus.demo
"$ADB" -s "$VULTUS_ADB_SERIAL" shell pm clear com.vultus.demo
"$ADB" -s "$VULTUS_ADB_SERIAL" uninstall com.vultus.demo
```

Confirmar ausência de arquivos temporários ou imagens residuais no aparelho e no workspace.
