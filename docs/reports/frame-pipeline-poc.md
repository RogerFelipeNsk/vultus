# Relatório de Pipeline de Frames YUV — Host PoC (T07)

**Data:** 2026-12-15  
**Escopo:** Avaliação das estratégias (a) vs. (b), impacto do pré-filtro anti-aliasing (`> 2×`), validação contra vetores independentes do OpenCV, testes ponta a ponta `--ignored` e orçamentos executáveis de `frame_convert` e `detect_align_embed_yuv` em [`bench/budgets.toml`](../../bench/budgets.toml) (`REQ-CAP-002`, `REQ-PRF-001`, `REQ-PRF-003`).  
**Especificação:** [`docs/specs/frame-pipeline.md`](../specs/frame-pipeline.md)  
**Dados brutos reproduzíveis:** [`bench/results/T07/macos-aarch64.json`](../../bench/results/T07/macos-aarch64.json)

---

## 1. Estratégia (a) vs. Estratégia (b) nas três resoluções

Medido em processo isolado (`bench_worker --runtime tract --threads 1`, perfil `release` com `lto = "fat"`, host `apple-m1-pro`, `Apple M1 Pro`, `rustc 1.100.1`) alternando frames `NV21` e `YUV_420_888` (`pixel_stride = 2`, planos sobrepostos, `row_stride = sw + 64`) com `Rotation::Deg90` e `mirrored = true`:

- **Estratégia (a):** converter o quadro inteiro do sensor para `Rgb8` em pé (`convert_frame_to_rgb_into`) e depois executar `preprocess_letterbox_nchw_into` (`128×128`) + `align_face_112x112_into` (`112×112`) sobre o buffer RGB.
- **Estratégia (b) [escolhida]:** amostrar diretamente dos planos YUV com a transformação composta (`128×128` com pré-filtro `2×2` quando fator `> 2.0` + `112×112` com composição afim Umeyama × orientação), sem buffer RGB intermediário em resolução cheia.

| Resolução | Estratégia (a) `p50 / p95` | Buffer RGB intermediário | Estratégia (b) c/ pré-filtro `p50 / p95` | Estratégia (b) s/ pré-filtro `p50 / p95` | Ganho (b) vs. (a) (`p95`) |
|---|---:|---:|---:|---:|---:|
| `640×480` | `2.103 / 2.208 ms` | `0.92 MB` | **`0.457 / 0.472 ms`** | `0.688 / 0.719 ms` | **`4.7×` mais rápido** |
| `1280×720` | `5.811 / 6.081 ms` | `2.76 MB` | **`0.423 / 0.446 ms`** | `0.603 / 0.638 ms` | **`13.6×` mais rápido** |
| `1920×1080` | `12.837 / 13.352 ms` | `6.22 MB` | **`0.426 / 0.449 ms`** | `0.610 / 0.639 ms` | **`29.7×` mais rápido** |

**Conclusão:** Na estratégia (b), o custo de `frame_convert` (`128×128` + `112×112`) permanece constante em **~0.42–0.47 ms** independentemente da resolução da câmera (`480p`, `720p` ou `1080p`), com **0 bytes** de buffer intermediário em resolução cheia e **0 alocações por frame em regime** (comprovado via `stats_alloc` em [`crates/vultus-infer/tests/zero_alloc.rs`](../../crates/vultus-infer/tests/zero_alloc.rs)). A estratégia (a) foi descartada do caminho de inferência e mantida apenas em `convert_frame_to_rgb_into` para validação pixel-a-pixel contra o OpenCV.

---

## 2. Pré-filtro de redução forte (`> 2×`) e precisão em 720p / 1080p

Na redução de `1280×720` (fator `10×`) e `1920×1080` (fator `15×`) para o tensor `128×128` do `BlazeFace`, a amostragem bilinear pontual sofre *aliasing* severo. Implementamos um pré-filtro box `2×2` desenrolado diretamente no espaço de sensor (4 somas inteiras em `(Y, U, V)` + 1 conversão BT.601 em `f32` por pixel de saída):

| Canvas (`YUV_420_888 ps=2, Deg90, mirrored`) vs. `Rgb8` em pé | Sem pré-filtro (`IoU` / `kp_px`) | Com pré-filtro box `2×2` (`IoU` / `kp_px` / `cos`) |
|---|---|---|
| `1280×720` (fator `10×`) | `IoU = 0.8781`, `kp > 10 px` (reprova) | **`IoU = 0.9976`, `kp = 0.505 px`, `cos = 0.99608`** |
| `1920×1080` (fator `15×`) | `IoU = 0.8530`, `kp > 10 px` (reprova) | **`IoU = 0.9963`, `kp = 0.632 px`, `cos = 0.99796`** |

O pré-filtro box `2×2` com somatório inteiro é **mais rápido** que a amostragem bilinear em `f32` (`0.446 ms` vs. `0.638 ms` em `720p`, e também reduziu o `preprocess` RGB da T06 de `0.174 ms` para `0.138 ms` em `p95`), eliminando o *aliasing* sem custo adicional.

---

## 3. Correção contra OpenCV e testes ponta a ponta (`--ignored`)

- **Vetores independentes (`cargo xtask gen-yuv-vectors`):** gerados deterministicamente via `uv` com `opencv-python-headless==4.11.0.86` e `numpy==2.2.3` (`PYTHONHASHSEED=0`), versionados em [`crates/vultus-infer/tests/data/yuv_opencv_vectors.bin`](../../crates/vultus-infer/tests/data/yuv_opencv_vectors.bin) (`33 620 B`, `32` vetores `16×12` não quadrados cobrindo `NV21`, `NV12`, `I420`, `YUV_420_888` `ps=1` e `ps=2` sobreposto, `Full` via `COLOR_YCrCb2RGB`, `Limited` via `COLOR_YUV2RGB_*`, e as 8 combinações `Rotation × mirrored`). Erro máximo observado em todos os 32 vetores: **`≤ 1` nível em 8 bits**.
- **Testes negativos que mordem ([`crates/vultus-infer/tests/yuv_pipeline.rs`](../../crates/vultus-infer/tests/yuv_pipeline.rs)):** troca `U↔V` (`diff > 100`), faixa `Limited` tratada como `Full` (`diff > 15`), rotação dupla (`diff > 100` e desvio `> 100 px`), e espelho ignorado (`diff > 100` e desvio `> 300 px`).
- **Ponta a ponta nas 10 fixtures ([`crates/vultus-infer/tests/model_eval.rs`](../../crates/vultus-infer/tests/model_eval.rs)):** cada fixture (ajustada para dimensões pares por corte de no máximo `1 px` à direita/fundo) codificada em `NV21` e `YUV_420_888` (`ps=2`, planos sobrepostos, padding de `row_stride`, `Deg90`/`Deg270`, `mirrored = true`) obteve `1` rosto em todas as imagens, **`min_iou = 0.9970`** (limite `≥ 0.90`), **`max_kp_px = 0.299 px`** (limite `≤ 3.0 px`), **`min_cos = 0.99679`** (limite `≥ 0.98`, perda `~0.3%` esperada pela subamostragem 4:2:0) e **sanidade 1:1 preservada** nas 3 identidades; o caso negativo com o mesmo buffer espelhado declarado como `mirrored = false` falhou na checagem de keypoints.

---

## 4. Orçamentos ativos em `bench/budgets.toml` (`apple-m1-pro`, `tract`)

| ID | Status | Estágio | Métrica | Medido (`perf`) | Linha de base | Limite | Regra T06 |
|---|---|---|---|---:|---:|---:|---|
| `host-dev.macos-arm64.tract.frame_convert.p50_ms` | `active` | `frame_convert` | `p50_ms` | `0.423 ms` | `0.423 ms` | `0.650 ms` | `ceil_0.05(max(1.50x, +0.15))` |
| `host-dev.macos-arm64.tract.frame_convert.p95_ms` | `active` | `frame_convert` | `p95_ms` | `0.446 ms` | `0.446 ms` | `0.700 ms` | `ceil_0.05(max(1.50x, +0.15))` |
| `host-dev.macos-arm64.tract.frame_convert.p99_ms` | `report` | `frame_convert` | `p99_ms` | `0.459 ms` | `0.459 ms` | `0.750 ms` | informativo (H3) |
| `host-dev.macos-arm64.tract.frame_convert_640x480.p95_ms` | `report` | `frame_convert_640x480` | `p95_ms` | `0.472 ms` | `0.472 ms` | `0.750 ms` | informativo (T07) |
| `host-dev.macos-arm64.tract.frame_convert_1920x1080.p95_ms` | `report` | `frame_convert_1920x1080` | `p95_ms` | `0.449 ms` | `0.449 ms` | `0.700 ms` | informativo (T07) |
| `host-dev.macos-arm64.tract.detect_align_embed_yuv.p50_ms` | `active` | `detect_align_embed_yuv` | `p50_ms` | `18.50 ms` | `18.498 ms` | `23.500 ms` | `ceil_0.5(baseline * 1.25)` |
| `host-dev.macos-arm64.tract.detect_align_embed_yuv.p95_ms` | `active` | `detect_align_embed_yuv` | `p95_ms` | `19.10 ms` | `19.102 ms` | `24.000 ms` | `ceil_0.5(baseline * 1.25)` |
| `host-dev.macos-arm64.tract.detect_align_embed_yuv.p99_ms` | `report` | `detect_align_embed_yuv` | `p99_ms` | `19.58 ms` | `19.583 ms` | `29.500 ms` | informativo (H3) |

Os orçamentos da T06 permaneceram todos verdes (`preprocess p95 = 0.138 ms <= 0.350 ms`, `align p95 = 0.184 ms <= 0.300 ms`, `detect_align_embed p95 = 19.04 ms <= 23.50 ms`, `process.peak_rss_mb = 202.5 MB <= 223.0 MB`, `core_probe.stripped_bytes = 13 442 816 B <= 14 115 840 B`).
