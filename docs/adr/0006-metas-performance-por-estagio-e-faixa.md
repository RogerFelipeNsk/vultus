# 0006 — Metas de performance, memória e tamanho por estágio e faixa de aparelho

- **Status:** Aceito
- **Decidido por:** RogerFelipeNsk, 2026-12-15 — Opção B, conforme recomendação.
- **Data:** 2026-12-15

## Contexto

Conforme `docs/plans/plan.md` (§12, §16) e a revisão em `docs/plans/plan-revised.md` (P5, L7), as metas preliminares únicas de `1.000 ms`, `150 MB` e `30 MB` são ambíguas e provavelmente incompatíveis quando aplicadas indiscriminadamente a todo o fluxo (incluindo desafios ativos de liveness, múltiplas ABIs e quatro modelos simultâneos: detecção, qualidade, reconhecimento e PAD passivo).

Além disso, em aparelhos de entrada, o custo de cópia e conversão YUV→RGB e rotação entre CameraX/AVFoundation e o core Rust frequentemente domina a latência total, precisando ser medido separadamente da inferência neural.

## Opções consideradas

### Opção A — Manter metas globais únicas (`1.000 ms`, `150 MB`, `30 MB`) para todo fluxo e aparelho
- **Prós:** simplicidade de comunicação em alto nível.
- **Contras:** inviável para desafios ativos (que duram vários segundos por interação humana); mascara gargalos entre captura, conversão de frame e inferência; não diferencia aparelhos de entrada de flagships nem download vs. instalado por ABI.

### Opção B — Estruturar metas provisórias por estágio (`cold_start`, `time_to_accepted_capture`, `frame_to_decision`, `active_challenge`), por componente (`frame_convert`, `detect`, `quality`, `embed`, `pad_passive`), por faixa de hardware (`low`, `mid`, `high`) e orçamento de tamanho por artefato em `targets.toml`
- **Prós:** separa o fluxo interativo humano (`time_to_accepted_capture`, `active_challenge`) do pipeline determinístico pós-captura (`frame_to_decision`); explicita premissas pendentes e marca parcelas não medidas como `"TBD"` até os benchmarks do PoC; prepara a base direta para o futuro `budgets.toml` automatizado.
- **Contras:** exige instrumentação mais granular já no PoC e definição formal dos dispositivos concretos de referência (decisão D4 do usuário).

## Recomendação

Adotar a **Opção B**: substituir as metas genéricas pelo modelo estruturado em [targets.toml](../requirements/targets.toml), mantendo `1.000 ms` (`frame_to_decision` p95 na faixa `mid`), `150 MB` (`peak_rss_mb`) e `30 MB` (orçamento de download) apenas como **premissas provisórias** explicitamente marcadas (`provisional = true`) até a execução dos benchmarks reais em dispositivo físico no PoC e a definição dos aparelhos de referência (D4).

## Consequências

- Os benchmarks do PoC deverão instrumentar separadamente conversão/rotação de frames (`frame_convert`) e cada etapa de inferência, reportando `p50/p95/p99` e pico RSS.
- O orçamento de tamanho distinguirá download por ABI/componente de tamanho instalado, avaliando impacto real de modelos compactos (ex.: família MobileFaceNet) antes de fechar o orçamento do MVP.
- Nenhum número arbitrário é inventado para subcomponentes não medidos; valores pendentes permanecem `"TBD"` até medição reproduzível.

## Requisitos afetados

- `REQ-PRF-001`, `REQ-PRF-002`, `REQ-PRF-003`, `REQ-PRF-004`, `REQ-PRF-005`, `REQ-PRF-006`
