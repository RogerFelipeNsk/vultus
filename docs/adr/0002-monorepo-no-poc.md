# 0002 — Monorepo durante o Proof of Concept (PoC)

- **Status:** Aceito
- **Decidido por:** RogerFelipeNsk, 2026-12-15 (tudo em um único repositório)
- **Data:** 2026-12-15

## Contexto

O documento de requisitos (`docs/plans/plan.md` §13) prevê repositórios separados para core Rust, integrações de plataforma, backend Go e benchmarks. Contudo, na fase de PoC os contratos entre o core Rust, os bindings nativos e as ferramentas de medição ainda estão em rápida evolução.

Manter múltiplos repositórios antes da estabilização dos contratos introduz atrito de sincronização, versionamento prematuro e duplicação de CI.

## Decisão

Durante o PoC, manter todo o código em um único monorepo com a seguinte estrutura prevista:

- `crates/` — crates do core em Rust (`vultus-core` e futuros módulos)
- `xtask/` — automação de build, quality gates e self-tests
- `platforms/android/` — integração nativa piloto em Android (a criar em tarefas futuras)
- `platforms/ios/` — spike/integração iOS (a criar em tarefas futuras)
- `bench/` — suíte de benchmarks e avaliação (a criar em tarefas futuras)
- `docs/` — arquitetura, planos e ADRs

A separação nos repositórios previstos em `plan.md` §13 será reavaliada quando os contratos públicos do core e bindings estabilizarem (MVP/Alpha).

## Alternativas consideradas

- **Criar repositórios separados desde o início:** descartada por overhead de coordenação e CI antes dos primeiros protótipos funcionais.

## Consequências

- Iteração rápida entre core, FFI, apps de demonstração e benchmarks sob um único gate (`cargo xtask ci`).
- Quando ocorrer a extração para repositórios separados na transição MVP/Alpha, será necessário definir publicação de artefatos e matriz de compatibilidade entre versões.
