# Linha de Base e Orçamentos Executáveis — Host PoC (T06)

**Data:** 2026-12-15  
**Escopo:** Transformação das metas de [`targets.toml`](../requirements/targets.toml) em orçamentos executáveis em [`bench/budgets.toml`](../../bench/budgets.toml), aplicáveis via `cargo xtask perf` e `cargo xtask size` (`REQ-PRF-001`, `REQ-PRF-003`, `REQ-PRF-004`, `REQ-PRF-005`, `REQ-PRF-006`, [ADR-0006](../adr/0006-metas-performance-por-estagio-e-faixa.md), [ADR-0011](../adr/0011-runtime-de-inferencia-poc.md)).  
**Dados brutos reproduzíveis:** [`bench/results/T06/macos-aarch64.json`](../../bench/results/T06/macos-aarch64.json)

---

## 1. Máquina, toolchain e método

| Item | Valor |
|---|---|
| Host / SO / Arch | `macos-aarch64` (`platform = "macos-arm64"`) |
| CPU / Seletor `host` | `Apple M1 Pro` (10 cores físicos / 10 lógicos) → `host = "apple-m1-pro"` |
| Rustc | `rustc 1.100.1 (20ddd0171 2026-11-25)` |
| Perfil de compilação | `release` (`opt-level = 3`, `lto = "fat"`, `codegen-units = 1`, `panic = "abort"`, `strip = "symbols"`) |
| Runtime padrão avaliado | `tract-onnx 0.23.11` (`rt-tract`, 1 thread CPU, Rust puro — [ADR-0011](../adr/0011-runtime-de-inferencia-poc.md)) |
| Modelos | `blazeface-short-range-onnx` (`425 659 B`, SHA-256 `2d83bf71...`), `sface-2021dec-onnx` (`38 696 353 B`, SHA-256 `0ba9fbfa...`, `internal-poc`) |
| Protocolo `cargo xtask perf` | `bench_worker` isolado sob `/usr/bin/time -l`; `warmup = 20`, `N = 200` iterações alternando as 10 fixtures; 1 execução limpa ou mediana de `K = 3` execuções em caso de falha inicial |

### Normalização do seletor `host` (H1)
Orçamentos de latência e RSS são vinculados à máquina específica via campo `host` (enquanto orçamentos de tamanho omitem `host` porque dependem apenas de toolchain/target):
- Origem no macOS: `sysctl -n machdep.cpu.brand_string` (ex.: `"Apple M1 Pro"`). Em Linux: primeiro valor não vazio de `model name` / `Model` / `Hardware` em `/proc/cpuinfo`.
- Regra de normalização (`normalize_host_slug`): converter ASCII para minúsculas e substituir qualquer sequência contígua de caracteres não alfanuméricos por um único `-`, removendo `-` das extremidades (`"Apple M1 Pro"` → `"apple-m1-pro"`).
- Em máquinas onde nenhum orçamento casa com `(platform, host)`, `cargo xtask perf` exibe `"AVISO: sem orçamentos para esta máquina (<host>, plataforma <platform>)"` e sai com código `0`.

---

## 2. Variação entre execuções e estratégia anti-ruído

Medimos 3 execuções consecutivas de `cargo xtask bench-runtime` (pré-implementação) e 3 execuções consecutivas de `cargo xtask perf` (pós-implementação, após `cargo xtask perf --update-baseline`) sem alteração de código:

| Estágio / Métrica | Run 1 | Run 2 | Run 3 | Variação (min..max) | Observação |
|---|---:|---:|---:|---|---|
| `cold_start` (`cold_ms`) | 219.81 ms | 225.87 ms | 217.06 ms | 8.81 ms (~4.0%) | Soma `cold_bf + cold_sf` |
| `preprocess` (`p50_ms` / `p95_ms`) | 0.158 / 0.168 ms | 0.164 / 0.172 ms | 0.164 / 0.176 ms | ~4–5% | Sub-milissegundo |
| `align` (`p50_ms` / `p95_ms`) | 0.131 / 0.135 ms | 0.131 / 0.136 ms | 0.136 / 0.139 ms | ~3% *(em pré-medição, preempção elevou `p95` a `0.172 ms`, +23%)* | Sub-milissegundo |
| `detect` (`p50_ms` / `p95_ms`) | 1.99 / 2.05 ms | 1.99 / 2.04 ms | 2.08 / 2.17 ms | ~4–6% | BlazeFace 128×128 |
| `embed` (`p50_ms` / `p95_ms`) | 16.08 / 16.63 ms | 16.57 / 16.91 ms | 16.69 / 17.37 ms | ~3.8% / ~4.4% | SFace 112×112 |
| `detect_align_embed` (`p50_ms` / `p95_ms`) | 17.56 / 18.63 ms | 18.05 / 18.41 ms | 18.29 / 19.05 ms | ~4.2% / ~3.5% | E2E por rosto |
| `process` (`peak_rss_mb`) | 196.4 MB | 202.3 MB | 193.4 MB | 8.9 MB (~4.5%) | `ru_maxrss` macOS |

**Estratégia adotada:**
1. Aquecimento fixo (`20` iterações) e `N = 200` amostras por estágio em processo isolado.
2. Caminho rápido de 1 execução (~9 s) quando todos os orçamentos ativos passam; se qualquer orçamento estourar, reexecuta até completar `K = 3` execuções e decide pela **mediana das 3 execuções** para filtrar picos transitórios do escalonador sem mascarar regressões reais (ex.: `S19`).
3. **`p99_ms` como `status = "report"` (H3):** com `N = 200`, `p99` representa apenas a 2ª maior amostra (alta variância de cauda, como o pico de `9.59 ms` observado no BlazeFace na T05b). Mantê-lo como `status = "report"` exibe o valor e a folga de referência na tabela sem falsos positivos e sem multiplicar o tempo do gate por `5×` (`N >= 1000`).

---

## 3. Regra de margem e tabela de orçamentos `host-dev`

| Categoria | Regra de margem | Justificativa |
|---|---|---|
| Latência `>= 1 ms` (`p50_ms`, `p95_ms`, `cold_ms`) | `ceil_0.5(baseline * 1.25)` | +25% cobre ~4–6× a variação típica de 3.5–6% mantendo sensibilidade a regressões. |
| Latência sub-ms (`preprocess`, `align`, `< 1 ms`) | `ceil_0.05(max(baseline * 1.50, baseline + 0.15))` | Piso `+0.15 ms` evita falso positivo por preempção de ~50–100 µs do SO. |
| Caudas `p99_ms` (`status = "report"`) | `ceil_0.5(max(baseline * 1.50, baseline + 0.50))` *(ou `+0.25`, step `0.05` em sub-ms)* | Referência informativa na tabela sem reprovar por ruído de 2 amostras. |
| Memória (`peak_rss_mb`) | `ceil_1(baseline * 1.15)` | +15% cobre variação de ~4.5% do alocador/VM do macOS. |
| Tamanho binário (`core_probe`) | `ceil_kib(baseline * 1.05)` | +5% absorve pequenas mudanças de patch sem esconder novas dependências. |
| Tamanho modelos (`download_bytes`, `installed_bytes`) | `exact(manifest.size_bytes)` | Artefatos pinados por SHA-256 em [`models/manifest.toml`](../../models/manifest.toml). |

### 3.1 Orçamentos de latência e RSS (`host = "apple-m1-pro"`)

| ID | Status | Estágio | Métrica | Linha de base | Limite | Regra |
|---|---|---|---|---:|---:|---|
| `host-dev.macos-arm64.tract.cold_start.cold_ms` | `active` | `cold_start` | `cold_ms` | `221.657 ms` | `277.500 ms` | `ceil_0.5(baseline * 1.25)` |
| `host-dev.macos-arm64.tract.preprocess.p50_ms` | `active` | `preprocess` | `p50_ms` | `0.163 ms` | `0.350 ms` | `ceil_0.05(max(1.50x, +0.15))` |
| `host-dev.macos-arm64.tract.preprocess.p95_ms` | `active` | `preprocess` | `p95_ms` | `0.174 ms` | `0.350 ms` | `ceil_0.05(max(1.50x, +0.15))` |
| `host-dev.macos-arm64.tract.preprocess.p99_ms` | `report` | `preprocess` | `p99_ms` | `0.187 ms` | `0.450 ms` | informativo (H3) |
| `host-dev.macos-arm64.tract.detect.p50_ms` | `active` | `detect` | `p50_ms` | `2.080 ms` | `3.000 ms` | `ceil_0.5(baseline * 1.25)` |
| `host-dev.macos-arm64.tract.detect.p95_ms` | `active` | `detect` | `p95_ms` | `2.194 ms` | `3.000 ms` | `ceil_0.5(baseline * 1.25)` |
| `host-dev.macos-arm64.tract.detect.p99_ms` | `report` | `detect` | `p99_ms` | `2.305 ms` | `3.500 ms` | informativo (H3) |
| `host-dev.macos-arm64.tract.align.p50_ms` | `active` | `align` | `p50_ms` | `0.136 ms` | `0.300 ms` | `ceil_0.05(max(1.50x, +0.15))` |
| `host-dev.macos-arm64.tract.align.p95_ms` | `active` | `align` | `p95_ms` | `0.151 ms` | `0.300 ms` | `ceil_0.05(max(1.50x, +0.15))` *(mantido s/ afrouxar)* |
| `host-dev.macos-arm64.tract.align.p99_ms` | `report` | `align` | `p99_ms` | `0.170 ms` | `0.400 ms` | informativo (H3) |
| `host-dev.macos-arm64.tract.embed.p50_ms` | `active` | `embed` | `p50_ms` | `16.522 ms` | `21.000 ms` | `ceil_0.5(baseline * 1.25)` |
| `host-dev.macos-arm64.tract.embed.p95_ms` | `active` | `embed` | `p95_ms` | `17.564 ms` | `22.000 ms` | `ceil_0.5(baseline * 1.25)` |
| `host-dev.macos-arm64.tract.embed.p99_ms` | `report` | `embed` | `p99_ms` | `17.922 ms` | `27.000 ms` | informativo (H3) |
| `host-dev.macos-arm64.tract.detect_align_embed.p50_ms` | `active` | `detect_align_embed` | `p50_ms` | `18.246 ms` | `23.000 ms` | `ceil_0.5(baseline * 1.25)` |
| `host-dev.macos-arm64.tract.detect_align_embed.p95_ms` | `active` | `detect_align_embed` | `p95_ms` | `18.738 ms` | `23.500 ms` | `ceil_0.5(baseline * 1.25)` |
| `host-dev.macos-arm64.tract.detect_align_embed.p99_ms` | `report` | `detect_align_embed` | `p99_ms` | `19.247 ms` | `29.000 ms` | informativo (H3) |
| `host-dev.macos-arm64.tract.process.peak_rss_mb` | `active` | `process` | `peak_rss_mb` | `194.109 MB` | `223.000 MB` | `ceil_1(baseline * 1.15)` *(mantido s/ afrouxar)* |

### 3.2 Orçamentos de tamanho (`macos-arm64` / `all`, sem seletor `host`)

| ID | Componente | Métrica | Linha de base | Limite | Observação |
|---|---|---|---:|---:|---|
| `host-dev.macos-arm64.tract.core_probe.stripped_bytes` | `core_probe` (`size_probe_tract`) | `stripped_bytes` | `13 442 816 B (12.82 MB)` | `14 115 840 B (13.46 MB)` | `rustc 1.100.1`, `lto=fat`, `strip=symbols` |
| `host-dev.all.none.model_blazeface_onnx.download_bytes` | `blazeface-short-range-onnx` | `download_bytes` | `425 659 B (0.41 MB)` | `425 659 B` | Igual ao arquivo em disco no host |
| `host-dev.all.none.model_blazeface_onnx.installed_bytes` | `blazeface-short-range-onnx` | `installed_bytes` | `425 659 B (0.41 MB)` | `425 659 B` | Peso ONNX não comprimido em disco |
| `host-dev.all.none.model_sface_onnx.download_bytes` | `sface-2021dec-onnx` | `download_bytes` | `38 696 353 B (36.90 MB)` | `38 696 353 B` | Igual ao arquivo em disco no host |
| `host-dev.all.none.model_sface_onnx.installed_bytes` | `sface-2021dec-onnx` | `installed_bytes` | `38 696 353 B (36.90 MB)` | `38 696 353 B` | Peso ONNX FP32 (`internal-poc`) |

---

## 4. Análise de memória: de onde vêm os ~194 MB (§2.3)

### 4.1 Ferramenta e limitações no macOS
Medimos cada fase em **processo filho isolado** (`bench_worker --runtime tract --threads 1 --stop-after <fase>`) sob `/usr/bin/time -l` (3 repetições por fase), complementado por `vmmap -summary` durante pausa logo após a carga do SFace.

**Limitações do método no macOS (Darwin):**
1. `maximum resident set size` (`ru_maxrss`) vem em **bytes** (ao contrário do Linux, que usa KiB) e é uma **marca d'água monotônica**: qualquer pico transitório de alocação permanece registrado como máximo mesmo depois de a memória ser liberada.
2. `peak memory footprint` (contabilidade de páginas sujas/comprimidas do kernel XNU) exclui páginas limpas compartilhadas de bibliotecas do sistema, ficando tipicamente ~5–6 MiB abaixo do `ru_maxrss`.
3. O alocador padrão do macOS (`libmalloc`) usa *Deferred Reclaim* para blocos grandes liberados (`Malloc Large (empty)`), mantendo páginas já liberadas como residentes/sujas até pressão de memória no sistema.

### 4.2 RSS medido por fase (antes vs. depois da otimização em `loader.rs` / `tract_rt.rs`)

Aplicamos uma mudança de baixo risco em [`loader.rs`](../../crates/vultus-infer/src/loader.rs) (`Vec::with_capacity(file.len())` em vez de crescimento exponencial 32→64 MiB) e [`tract_rt.rs`](../../crates/vultus-infer/src/tract_rt.rs) (`drop(bytes)` logo após `model_for_read`, antes de `into_optimized()` / `into_runnable()`), mantendo os testes `--ignored` de consistência da T05b verdes:

| Fase isolada (`--stop-after`) | Antes: `ru_maxrss` med. (MiB) | Antes: `footprint` med. (MiB) | Depois: `ru_maxrss` med. (MiB) | Depois: `footprint` med. (MiB) | O que acontece na fase |
|---|---:|---:|---:|---:|---|
| `empty` | 3.09 | 1.66 | **3.06** | **1.63** | Binário + runtime mínimo Rust |
| `frames` | 13.72 | 12.19 | **13.67** | **12.17** | Carga das 10 fixtures RGB (`6.76 MiB` raw) |
| `load-blazeface` | 24.77 | 19.61 | **24.42** | **19.27** | +BlazeFace ONNX (`425 KB`): `+10.75 MiB` |
| `load-sface-only` | 193.83 | 188.45 | **188.80** | **183.41** | SFace ONNX (`38.7 MB`) sem BlazeFace: **`+175 MiB`!** |
| `load-sface` | 191.52 | 185.83 | **191.27** | **185.53** | BlazeFace + SFace carregados |
| `first-infer` | 197.11 | 191.05 | **186.58** | **180.47** | 1ª execução `detect → align → embed` |
| `steady` (`N = 200`) | 193.83 | 187.80 | **193.84** | **187.70** | 20 warmups + 200 iterações |

### 4.3 Causa raiz revelada pelo `vmmap -summary`
Inspecionando o processo pausado imediatamente após `load-sface-only` (onde `current_rss = 183.88 MiB`):
- **Objetos vivos realmente alocados no heap (`DefaultMallocZone`):** apenas **`48.0 MiB`** (`2 675` alocações — pesos empacotados e plano executável do SFace).
- **Memória já liberada mas retida pelo `libmalloc` (`empty`):** **`117.1 MiB`** (`106.3 MiB` em `Malloc Large (empty)` + `10.8 MiB` em `Malloc Small (empty)`).
- **Explicação:** praticamente **100% dos ~194 MB vêm do pico transitório durante `TractSfaceEmbedder::load`**, quando o pipeline do `tract-onnx` mantém simultaneamente representações intermediárias da carga ONNX (`bytes` `38.7 MB` → AST `prost::ModelProto` → `InferenceModel` → `TypedModel` → `into_optimized()` empacotando pesos de convolução/matmul). Assim que `load()` retorna, sobram **~48 MiB vivos** para o SFace; no macOS, o `ru_maxrss` preserva a marca d'água desse pico (~190 MB) e o `libmalloc` posterga a devolução das páginas liberadas.

### 4.4 A premissa de 150 MB no celular (`REQ-PRF-004`) é plausível?
**Sim, desde que o SDK não carregue um `.onnx` FP32 de 38.7 MB pelo parser `tract-onnx` de uma só vez.** Para manter o pico real abaixo de 150 MB no Android/iOS com 4 modelos (detecção, qualidade, embedding, PAD passivo):
1. **Modelos comerciais compactos/quantizados (T08/T10):** substituir o SFace FP32 (`38.7 MB`) por modelos móveis da família MobileFaceNet/ghost (`~4–12 MB` em FP16/INT8), reduzindo o pico de parsing/empacotamento de ~180 MB para ~20–45 MB por modelo.
2. **Eliminar o pico do parser ONNX em runtime:** converter modelos para **NNEF** (`tract-nnef`) ou formato pré-otimizado/mmap (`LiteRT` `.tflite`), evitando construir `prost::ModelProto` + `InferenceModel` em RAM no dispositivo.
3. **Carga sequencial / sob demanda:** se mais de um modelo pesado coexistir na sessão, evitar carregá-los na mesma janela de pico ou liberar explicitamente modelos que só rodam uma vez antes de alocar os seguintes (no Android com `jemalloc`/`scudo`, devolução via `MADV_DONTNEED` é imediata, ao contrário do *Deferred Reclaim* do macOS).

---

## 5. Top-10 contribuições ao binário (`size_probe_tract`)

Medido via ligação `cargo rustc --release ... -- -C strip=none` + `nm -n -U` (sem instalação global de `cargo-bloat`; `__text` medido = `12 436 508 B` de `13 442 816 B` totais stripped):

| # | Crate | Bytes em `__text` | % do texto |
|---:|---|---:|---:|
| 1 | `tract_core` | 4 967 436 | 39.94% |
| 2 | `ndarray` | 1 222 200 | 9.83% |
| 3 | `core` | 911 708 | 7.33% |
| 4 | `tract_linalg` | 816 076 | 6.56% |
| 5 | `tract_data` | 792 132 | 6.37% |
| 6 | `tract_onnx` | 681 752 | 5.48% |
| 7 | `tract_hir` | 628 728 | 5.06% |
| 8 | `rustfft` | 589 056 | 4.74% |
| 9 | `tract_nnef` | 422 792 | 3.40% |
| 10 | `tract_onnx_opl` | 319 152 | 2.57% |

Destaques acionáveis para otimização futura de tamanho: `tract_core` (`lazy_im2col`, operadores genéricos de comparação `CompEq`/similares monomorfizados por tipo a ~62 KB cada), `tract_onnx_opl` (`ml::category_mapper` com `111.8 KB` sem uso em visão) e `rustfft` (`589 KB`, incluído transitivamente pelo grafo de operadores de `tract` mesmo sem FFT nos modelos faciais).

---

## 6. O que falta para as faixas mobile (`low` / `mid` / `high`)

Todas as faixas mobile e ABIs Android (`arm64-v8a`, `armeabi-v7a`) já constam como `status = "pending"` em [`bench/budgets.toml`](../../bench/budgets.toml) cobrindo os cinco estágios de `REQ-PRF-003` (`frame_convert`, `detect`, `quality`, `embed`, `pad_passive`) e componentes de tamanho:
- **T07:** instrumentação e orçamento de `frame_convert` (YUV→RGB e rotação).
- **T08:** definição dos aparelhos físicos de referência (decisão D4), build release das libs nativas Android (`arm64-v8a`, `armeabi-v7a`), medição real `tract` vs. `LiteRT` e preenchimento dos orçamentos `low`/`mid`/`high`.
- **T09:** spike iOS (`arm64`) e `XCFramework`.
- **T10:** modelos comerciais definitivos de qualidade e PAD passivo.
