# Qualidade Facial, Cadastro Biométrico e Verificação 1:1 — PoC Offline no Host (T10)

**Data:** 2026-12-17
**Escopo:** Prova offline da Fase 1 (`plan.md` §15; `REQ-ENR-002`, `REQ-VER-001`–`REQ-VER-005`, `REQ-POL-001`–`REQ-POL-005`, `REQ-MOD-001`, `REQ-MOD-007`, `REQ-TPL-004`, `REQ-TPL-005`, `REQ-PRV-003`, `REQ-PRV-004`, `REQ-LEG-005`, [ADR-0003](../adr/0003-niveis-assurance-resultado-offline.md), [ADR-0005](../adr/0005-template-versionado-selfie-e-novo-enrollment.md), [ADR-0010](../adr/0010-excecao-modelos-yellow-no-poc-interno.md), [ADR-0011](../adr/0011-runtime-de-inferencia-poc.md)).

> **Aviso de escopo e não alegação de produção (`REQ-LEG-005`, `REQ-POL-004`):** Este relatório registra uma prova técnica funcional offline executada exclusivamente no host (`macOS arm64`) com modelos `yellow` (`internal-poc`) e amostra de 10 imagens de referência interna. Os números abaixo **não** representam acurácia de produção (`FAR`/`FRR`), **não** calibram thresholds definitivos (adiados para T13) e **não** substituem validação em hardware móvel nem PAD/atestação de dispositivo.

---

## 1. Modelos, procedência, licenças e contratos

| Papel | Modelo (`registry.toml`) | Versão | Formato / Runtime | SHA-256 (`manifest.toml`) | Tamanho | Classificação / Uso |
|---|---|---|---|---|---:|---|
| Detecção facial | `blazeface-short-range` | `v1` (`v1-2023-04-26`) | ONNX derivado (`tract 0.23.11`) | `2d83bf713a7bf67b1d8d65b3d4eb297a4f1029bce51cf0d9f7723046648f10a7` | `425 659 B` | `green` (`distributable`) |
| Qualidade facial | `ediffiqa-tiny-2024jun` | `jun2024` | ONNX (`tract 0.23.11`) | `9426c899cc0f01665240cb7d9e7f98e18e24e456c178326c771a43da289bfc6a` | `7 272 678 B` | `yellow` (`internal-poc`, [ADR-0010](../adr/0010-excecao-modelos-yellow-no-poc-interno.md)) |
| Embedding facial | `sface-2021dec` | `2021dec` | ONNX (`tract 0.23.11`) | `0ba9fbfa01b5270c96627c4ef784da859931e02f04419c829e83484087c34e79` | `38 696 353 B` | `yellow` (`internal-poc`, [ADR-0010](../adr/0010-excecao-modelos-yellow-no-poc-interno.md)) |

### 1.1 Detalhes e atribuição do modelo de qualidade (`ediffiqa-tiny-2024jun`)
- **Fonte primária:** [`opencv/opencv_zoo` — `face_image_quality_assessment_ediffiqa`](https://github.com/opencv/opencv_zoo/tree/main/models/face_image_quality_assessment_ediffiqa) (`ediffiqa_tiny_jun2024.onnx`, ponteiro Git LFS oficial com `sha256` e `size 7272678` verificados).
- **Licença e atribuição:** Código e pesos licenciados sob **`CC-BY-4.0`** (*Attribution 4.0 International*); treino upstream (`LSIbabnikz/eDifFIQA`) baseado em `VGGFace2` (classificação **`yellow`**, restrito a `usage = "internal-poc"`, ausente de Git, AAR, APK, Swift Package, XCFramework e releases). Atribuição: *OpenCV Zoo `eDifFIQA(T)` / Žiga Babnik, Peter Peer, Vitomir Štruc, "eDifFIQA: Towards Efficient Face Image Quality Assessment based on Denoising Diffusion Probabilistic Models", IEEE TBIOM 2024*.
- **Contrato de entrada, alinhamento e saída (confirmado na fonte primária `ediffiqa.py`, `demo.py`, `loss.py`):**
  - **Alinhamento:** 4 pontos de referência `112×112` em `demo.py` (`REFERENCE_FACIAL_POINTS`), idênticos a `SFACE_TEMPLATE_112` em [`align.rs`](../../crates/vultus-infer/src/align.rs) usando Umeyama 2D sobre os 4 primeiros keypoints do `BlazeFace`.
  - **Layout e normalização:** NCHW `[1, 3, 112, 112]` `f32`, ordem de canais **RGB** (`cv.cvtColor(image, BGR2RGB)` em `ediffiqa.py`), normalização `((v / 255) - 0.5) / 0.5` = `(v - 127.5) / 127.5` (`Normalization::MinusOneToOne`, `[-1.0, 1.0]`).
  - **Saída e tratamento fora da faixa ([`quality.rs`](../../crates/vultus-infer/src/quality.rs)):** tensor `[1, 1]` `f32` de cabeça MLP linear (`Gemm`) treinada com alvos limitados em `[0.0, 1.0]` (`loss.py`: `torch.clamp(..., 0., 1.)`). Valores não finitos (`NaN`, `±Inf`) são **sempre rejeitados** com `InferenceErrorKind::RuntimeFailure` (`ErrorCode::InferenceFailed`, nunca convertidos em `Score`). Valores finitos eventualmente fora de `[0.0, 1.0]` por regressão linear são explicitamente limitados via `.clamp(0.0, 1.0)` em `interpret_ediffiqa_output` (nas 10 fixtures e imagens degradadas reais todas as saídas brutas permaneceram naturalmente em `[0.3544, 0.8734]`).

### 1.2 Verificação cruzada com referência independente
Comparação entre `TractEdiffiqaQualityAssessor` (`tract-onnx 0.23.11`), a referência oficial OpenCV Zoo (`cv2.dnn` 4.11.0 / `onnxruntime` 1.23.2) e `OrtEdiffiqaQualityAssessor` (`libonnxruntime 1.31.1` em macOS `arm64`):

- **Tensor zero `[0.0; 1×3×112×112]`:**
  - `cv2.dnn` (referência OpenCV Zoo): `0.1614017`
  - `tract-onnx 0.23.11`: `0.1614023` (diferença vs `cv2.dnn`: `5.7e-7`, tolerância `<= 1e-5`)
  - `libonnxruntime 1.31.1` (`ort`): `0.1622936` (diferença vs `tract`: `8.914e-4`)
- **Todas as 10 fixtures alinhadas (`id01_a`..`id07_a`):**
  - Diferença máxima observada `|tract - ort 1.31.1|` = **`0.0004352` (`4.35e-4`)** em `id02_a.jpg` (`tract = 0.8580139`, `ort = 0.8584492`).
  - Tolerância adotada contra `libonnxruntime 1.31.1` (`<= 1e-3`) justificada pelo pequeno desvio numérico de fusão/aproximação `Erf`/convolução do ORT `1.31.1` em ARM64 (~`4e-4`–`8.9e-4`), enquanto `tract` coincide com `cv2.dnn` na casa de `10^-6` e não altera nenhuma classificação do gate.

---

## 2. Arquitetura do fluxo e invariantes aplicados

Implementação em [`crates/vultus-infer/src/pipeline.rs`](../../crates/vultus-infer/src/pipeline.rs), [`tract_rt.rs`](../../crates/vultus-infer/src/tract_rt.rs) e [`ort_rt.rs`](../../crates/vultus-infer/src/ort_rt.rs), reutilizando integralmente os contratos de `vultus-core` sem alterar sua API pública:

1. **Detecção e face única utilizável:** `TractBlazeFaceDetector` exige exatamente 1 rosto com caixa válida e 6 keypoints finitos (`eye_span >= 1.0 px`). `0` rostos → `CaptureRejection::NoFaceDetected` (`CaptureIssue::FaceOutOfFrame`); `>= 2` rostos → `CaptureRejection::MultipleFacesDetected(n)` (`CaptureIssue::MultipleFaces`).
2. **Qualidade antes da extração:** `TractEdiffiqaQualityAssessor` gera `QualityAssessment` com `SignalOrigin::Model(ediffiqa-tiny-2024jun@jun2024)`. Em seguida `AcceptedCapture::try_new(quality, frame, &gate)` valida o `QualityGate` sobre o **mesmo `FrameRef`** antes de construir `BoundAlignedEmbedder` e invocar `Template::extract`. Qualquer reprovação ou `FrameMismatch` retorna sem acionar o extrator (`embed_calls == 0` provado via `AtomicUsize`).
3. **Cadastro efêmero 1:1 (`InMemoryEnrollmentStore`):** armazena apenas `Template` v1 serializado (`VLTT`) em `BTreeMap<OpaqueSubjectId, Vec<u8>>` em RAM, validando `encode`/`decode`, recusando substituição silenciosa (`AlreadyEnrolled`) e preservando o estado anterior diante de qualquer erro. Consulta a identidade desconhecida falha imediatamente (`UnknownIdentity`, `0` comparações 1:N). Sem persistência em disco e sem dados biométricos em `Debug`/logs.
4. **Separação entre comparação 1:1 e autorização (`VerificationOutcome`):**
   - **Thresholds experimentais de PoC (`REQ-POL-004`):** reutiliza diretamente `ThresholdPolicy::placeholder_defaults` (`min_quality = 0.70`, `min_similarity = 0.60`, banda inconclusiva `[0.45, 0.60)`), sem ajuste por pessoa nem afrouxamento pelos resultados.
   - **Sinais reais vs. ausentes:** no fluxo real no host, `quality` e `similarity` (`compare`) são reais; `liveness` (`PAD`) e `device_risk` são explicitamente **`None`**. Por isso, mesmo nos pares genuínos com `ComparisonMatchResult::Match`, `VerificationOutcome::evaluate` mantém `AssuranceLevel::OfflineUnattested` (`is_low_guarantee() == true`) e **jamais aprova**: emite `Decision::Inconclusive(RequireAdditionalStep)` (política padrão PoC) ou `Decision::Rejected(MissingRequiredSignal)` (política estrita `require_liveness = true` / `require_device_risk = true`).
   - **Teste isolado com sinais simulados:** em caso separado e explicitamente rotulado em [`quality_verification_e2e.rs`](../../crates/vultus-infer/tests/quality_verification_e2e.rs), sinais sintéticos de `LivenessAssessment` + `DeviceRiskAssessment` comprovam `Decision::Approved` para par genuíno e `Decision::Rejected(SimilarityBelowThreshold)` para impostor.

---

## 3. Resultados experimentais no host (`Apple M1 Pro`, `release`, `tract`)

Amostras conforme [`bench/fixtures/faces/PROVENANCE.toml`](../../bench/fixtures/faces/PROVENANCE.toml) (`10` imagens, `7` identidades, `3` pares genuínos `id01`–`id03`):

### 3.1 Matriz de qualidade e admissão (`min_quality = 0.70`)

| Fixture | Identidade | Confiança BlazeFace | Score `eDifFIQA(T)` | Decisão no `QualityGate` |
|---|---|---:|---:|---|
| `id01_a.jpg` | `id01` | `0.9813` | `0.8119` | Aceita (cadastro) |
| `id01_b.jpg` | `id01` | `0.8888` | `0.8537` | Aceita (prova genuína) |
| `id02_a.jpg` | `id02` | `0.9126` | `0.8580` | Aceita (cadastro) |
| `id02_b.jpg` | `id02` | `0.8916` | `0.8734` | Aceita (prova genuína) |
| `id03_a.jpg` | `id03` | `0.9132` | `0.8364` | Aceita (cadastro) |
| `id03_b.jpg` | `id03` | `0.9345` | `0.8322` | Aceita (prova genuína) |
| `id04_a.jpg` | `id04` | `0.9567` | **`0.6799`** | **Recusada (`QualityBelowGate < 0.70`, exclusão justificada)** |
| `id05_a.jpg` | `id05` | `0.9609` | `0.8583` | Aceita (cadastro/impostor) |
| `id06_a.jpg` | `id06` | `0.9724` | `0.8473` | Aceita (cadastro/impostor) |
| `id07_a.jpg` | `id07` | `0.8599` | `0.8234` | Aceita (cadastro/impostor) |

*Degradações em memória sobre `id01_a.jpg` (detectadas com 1 rosto e reprovadas na qualidade):* blur gaussiano (`sigma = 8.0`) → `0.3544` (`QualityBelowGate`, `embed_calls = 0`); escurecimento severo (`0.15×`) → `0.6369` (`QualityBelowGate`, `embed_calls = 0`).

### 3.2 Contagens agregadas e verificação 1:1

- **Tentativas de captura nas fixtures:** `10`
- **Recusas por detecção (0 ou >1 rostos):** `0`
- **Recusas por qualidade após detecção:** `1` (`id04_a.jpg`, `0.6799 < 0.70`, mantida sem ajustar threshold)
- **Capturas aceitas:** `9` (`6` identidades cadastradas: `id01`, `id02`, `id03`, `id05`, `id06`, `id07`)
- **Pares genuínos distintos (`id0X_b` vs `id0X_a`):** `3 / 3` correspondências (`Match`):
  - `id01_b` vs `id01`: similaridade `0.6565` (`Decision::Inconclusive(RequireAdditionalStep)`)
  - `id02_b` vs `id02`: similaridade `0.6525` (`Decision::Inconclusive(RequireAdditionalStep)`)
  - `id03_b` vs `id03`: similaridade `0.8988` (`Decision::Inconclusive(RequireAdditionalStep)`)
- **Comparações entre identidades (impostores sobre as 9 capturas aceitas × 6 cadastros):** `45 / 45` não correspondências (`NonMatch`), maior impostor `0.3351` (`< 0.45`), `0` falsos matches, `0` aprovações sem PAD/risco.

### 3.3 Tempos por estágio (`cargo xtask e2e`, `release`, `Apple M1 Pro`, `N = 48` verificações)

| Estágio | p50 (ms) | p95 (ms) | Média (ms) |
|---|---:|---:|---:|
| `detect` (`BlazeFace`) | `2.622` | `2.682` | `2.605` |
| `quality` (`eDifFIQA(T)`) | `9.442` | `9.678` | `9.456` |
| `align + embed` (`Umeyama + SFace`) | `15.652` | `16.100` | `15.669` |
| `compare_1to1` (`decode + cosseno`) | `0.002` | `0.003` | `0.002` |
| `policy` (`VerificationOutcome`) | `0.000` | `0.000` | `0.000` |
| **`total_verify`** | **`27.692`** | **`28.425`** | **`27.737`** |

*(Segunda execução consecutiva de `CARGO_NET_OFFLINE=true cargo xtask e2e` após a última alteração de código: `detect` p50 `2.620 ms`, `quality` p50 `9.430 ms`, `align+embed` p50 `15.220 ms`, `total_verify` p50 `27.235 ms` / p95 `27.682 ms`.)*

---

## 4. Reprodução offline, diagnóstico e limpeza

Comandos detalhados em [`CONTRIBUTING.md`](../../CONTRIBUTING.md):

```bash
# Preparação (requer rede uma única vez para preencher models/cache/)
cargo xtask fetch-models --only blazeface-short-range-tflite
cargo xtask fetch-models --only sface-2021dec-onnx
cargo xtask fetch-models --only ediffiqa-tiny-2024jun-onnx
cargo xtask fetch-models --only onnxruntime-macos-arm64
cargo xtask convert-models

# Execução offline reproduzível (sai != 0 em cache ausente, hash divergente ou teste ignorado)
cargo xtask e2e

# Diagnóstico de cache/manifesto e gate geral (portátil, sem exigir pesos yellow)
cargo xtask fetch-models --verify
cargo xtask models
cargo xtask ci

# Limpeza de pesos yellow internos no host
rm -rf models/cache/ediffiqa-tiny-2024jun-onnx models/cache/sface-2021dec-onnx
```

---

## 5. Limitações conhecidas e pendências

1. **Classificação `yellow` (`ADR-0010`):** `ediffiqa-tiny-2024jun` (`VGGFace2`) e `sface-2021dec` não podem ser embarcados em AAR, APK, XCFramework ou releases comerciais. Antes do MVP é obrigatório substituir por modelos `green`, treino próprio consentido ou parecer/licença comercial.
2. **Sinais antifraude ausentes (`PAD` e `device_risk`):** liveness passivo/ativo e atestação móvel (`Play Integrity` / `App Attest` / detecção de root/emulador/câmera virtual) não integram esta entrega; portanto o core mantém `Decision::Inconclusive` ou `Decision::Rejected` mesmo em matches genuínos.
3. **Hardware móvel (`T09b` e `bench/budgets.toml`):** medições acima são do host `Apple M1 Pro` (`macos-aarch64`). Latência/RSS dos estágios `quality` e `pad_passive` em dispositivos Android físicos (`low`/`mid`/`high`) e atualização de `bench/budgets.toml` ficam pendentes para hardware móvel e tarefa dedicada de PAD.
4. **Calibração empírica (`T13`, `REQ-POL-004`, `ADR-0007`):** `min_quality = 0.70` e `min_similarity = 0.60` são placeholders experimentais de PoC. Curvas DET/ROC, `FAR`/`FRR`/`FTA`/`FTE` e recorte demográfico dependem de T13 com datasets licenciados e modelos definitivos.
