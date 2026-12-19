# Changelog

Todas as mudanças relevantes deste projeto serão documentadas neste arquivo.

O formato segue [Keep a Changelog](https://keepachangelog.com/pt-BR/1.1.0/) e o versionamento segue [Semantic Versioning](https://semver.org/lang/pt-BR/).

## [Unreleased]

### Added
- Comando `cargo xtask fetch-fixtures [--verify]` e `docs/requirements/plan-refs.toml`; fotos de `bench/fixtures/faces/` deixam de ser versionadas (gate `models` reprova foto rastreada; `VULTUS_REQUIRE_FIXTURES=1` exige fotos no CI) e casos `S24`–`S26` no `selftest`. O gate `docs` não depende mais de `docs/plans/`.
- Fundação do repositório Git local (`main`), toolchain Rust `1.100.1` fixada e workspace Cargo (`crates/vultus-core`, `xtask`).
- Quality gates automatizados via `cargo xtask ci` (`fmt`, `policy`, `lint`, `test`, `doc`, `deny`) e prova de eficácia via `cargo xtask selftest`.
- Políticas de lint, formatação (`rustfmt.toml`, `clippy.toml`) e dependências (`deny.toml`).
- Workflow inicial de CI no GitHub Actions (`.github/workflows/ci.yml`).
- Licença provisória proprietária (`LICENSE`), `README.md`, `CONTRIBUTING.md` e ADRs iniciais (`0000`–`0002`).
- Rastreabilidade de requisitos em `docs/requirements/` (`requirements.toml`, `targets.toml`, `coverage.toml`) com geração determinística de `REQUIREMENTS.md` (`cargo xtask docs --write`).
- ADRs `0003`–`0009` (`Proposto`) formalizando decisões em aberto de assurance offline, telemetria zero por padrão, versionamento de templates/D2, metas por estágio/faixa, normas ISO/CEN e fairness, licenças/proteção de pesos e spike iOS/FFI/runtimes.
- Gate `docs` integrado ao `cargo xtask ci` e novos casos de validação negativa `S7`–`S10` (mais `docs` em `S0`) no `cargo xtask selftest`.
- Contrato mínimo do core Rust (`vultus-core`): módulos `error`, `frame`, `capture`, `model`, `signals`, `template`, `policy`, `assurance` e `verification` com invariantes garantidos pelo sistema de tipos (`AcceptedCapture`, `QualityGate`, `ApprovalFloor`, `PolicyVerdict`/`Decision::Approved` unforgeable, `Score` ≠ `Similarity`, comparação 1:1 vinculada ao `ModelId` e sem retenção de imagem/selfie).
- Especificação e implementação do formato binário versionado de template v1 em `docs/specs/template-format.md` com vetor golden (`crates/vultus-core/tests/data/template_v1.bin`) e testes `proptest` (`>= 10 000` casos de decodificação arbitrária).
- Novo gate `api` (`cargo xtask api` / `--write`) com snapshot determinístico em `crates/vultus-core/api/public-api.txt`, extensão do gate `docs` validando `REQ-*` em `crates/**/*.rs` e casos `S11`–`S13` (+ `api` em `S0`) no `cargo xtask selftest`.
- Gate `models` integrado ao `cargo xtask ci` (9º gate), fonte única de licenças em `models/licenses.toml`, manifesto de uso `models/manifest.toml`, comando `cargo xtask fetch-models` com verificação SHA-256 em streaming para `models/cache/` (`.gitignore`), fixtures faciais com `bench/fixtures/faces/PROVENANCE.toml` e casos `S14`–`S17` (+ `models` em `S0`) no `cargo xtask selftest`.
- Crate `crates/vultus-infer` (`#![forbid(unsafe_code)]`) atrás das features `rt-ort` (`ort` com `load-dynamic`) e `rt-tract` (`tract-onnx`) implementando `FaceDetector` e `FaceEmbedder`, pré-processamento letterbox compartilhado, decodificação BlazeFace Short-Range (896 âncoras + weighted NMS), alinhamento Umeyama 112×112, verificação SHA-256 no carregamento e testes de consistência/sanidade 1:1.
- Suporte a artefatos derivados (`derived_from`) e `[[runtime_artifact]]` em `models/manifest.toml`, comandos `cargo xtask convert-models` (BlazeFace TFLite→ONNX determinístico via `uv`) e `cargo xtask bench-runtime` (`bench/results/T05b/macos-aarch64.json`), regra de `vultus-core` sem dependências de runtime no gate `policy` (caso `S18` no `selftest`), relatório `docs/reports/runtime-eval-poc.md` e `docs/adr/0011-runtime-de-inferencia-poc.md` (`Proposto`).
- Orçamentos executáveis em `bench/budgets.toml` com gate leve `budgets` integrado ao `cargo xtask ci` (`S21`), comandos `cargo xtask perf` (`--update-baseline`/`--allow-relax`, `bench/results/T06/macos-aarch64.json`) e `cargo xtask size` (top-10 contribuições ao binário, job separado em `.github/workflows/ci.yml`), casos `S19`–`S20` no `cargo xtask selftest --slow`, otimização de leitura/descarte do buffer ONNX em `vultus-infer` e relatório `docs/reports/perf-baseline-poc.md`.
- Suporte completo a frames YUV 4:2:0 (`Nv12`, `Yuv420888` com `pixel_stride` 1 ou 2 e planos sobrepostos sem cópia), `FrameOrientation` (`Rotation` + `mirrored`) e `YuvRange` (`Full` JFIF / `Limited` BT.601-7) em `vultus-core`; amostragem direta composta do YUV (`128×128` com pré-filtro `2×2` para redução `> 2×` + `112×112` Umeyama) em `vultus-infer` com zero alocações por frame em regime (`stats_alloc`), helper `display_mirrored_*` para preview de UI, vetores de referência OpenCV (`cargo xtask gen-yuv-vectors` via `uv`), testes negativos/proptests/`--ignored` (incluindo canvases `1280×720` e `1920×1080`), orçamentos ativos de `frame_convert` + `detect_align_embed_yuv` em `bench/budgets.toml`, especificação em `docs/specs/frame-pipeline.md` e relatório em `docs/reports/frame-pipeline-poc.md`.
