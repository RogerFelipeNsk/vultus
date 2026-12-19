# ![Vultus — Facial Identity SDK](assets/capa.png)

SDK multiplataforma e offline-first para captura facial, avaliação de qualidade, liveness e verificação facial 1:1, com core compartilhado em Rust.

**Status:** experimental / privado

## Pré-requisitos

- Git e Rust via `rustup` (toolchain fixada em `rust-toolchain.toml`):

```bash
rustup toolchain install 1.100.1 --profile minimal -c rustfmt -c clippy
```

- `cargo-deny` (`0.20.2`) para auditoria de dependências (`cargo xtask deny`).

## Como rodar os gates

Executar todos os quality gates:

```bash
cargo xtask ci
```

Em ambiente sem acesso à rede (pula apenas a base de advisories do RustSec, mantendo licenças, bans e fontes):

```bash
cargo xtask ci --offline
```

Provar que os gates reprovam violações reais em cópia temporária isolada:

```bash
cargo xtask selftest
```
