# Contribuindo com o Vultus

Regra obrigatória: **todo PR passa em `cargo xtask ci`** antes de revisão ou merge.

## Quality gates (`cargo xtask`)

| Gate | Comando subjacente | O que garante |
|---|---|---|
| `fmt` | `cargo fmt --all -- --check` | Formatação consistente conforme `rustfmt.toml` |
| `policy` | `cargo metadata --no-deps --format-version 1` + raiz | `publish = false`, `license = "LicenseRef-Proprietary"`, `edition = "2024"`, `rust-version` definido, `vultus-core` sem dependências normais de runtime e ausência de outros arquivos `LICENSE*` |
| `docs` | `cargo xtask docs` | Validade de `docs/requirements/*.toml`, ADRs (`NNNN-slug.md` e status válido), links relativos em Markdown, referências `REQ-*` em `crates/**/*.rs` e sincronismo com `docs/requirements/REQUIREMENTS.md` |
| `models` | `cargo xtask models` | Valida [licenses.toml](models/licenses.toml), [registry.toml](models/registry.toml), [manifest.toml](models/manifest.toml) e [PROVENANCE.toml](bench/fixtures/faces/PROVENANCE.toml) sem rede |
| `budgets` | `cargo xtask budgets` | Valida esquema de [budgets.toml](bench/budgets.toml), requisitos, seletor `host` e cobertura dos estágios `REQ-PRF-003` |
| `lint` | `cargo clippy --workspace --all-targets --all-features -- -D warnings` | `unsafe_code` proibido, docs públicos obrigatórios, `clippy::pedantic` e proibição de `unwrap`/`expect`/`panic`/`dbg!` em código não-teste |
| `test` | `cargo test --workspace --all-features` | Testes unitários, de integração e doctests |
| `api` | `cargo xtask api` | Extrai a API pública de `vultus-core` via JSON do `rustdoc` (`RUSTC_BOOTSTRAP=1` restrito ao processo filho na toolchain fixada, `format_version = 61`) e compara com [public-api.txt](crates/vultus-core/api/public-api.txt) |
| `doc` | `RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps` | Documentação sem links quebrados ou warnings de rustdoc |
| `deny` | `cargo deny check` | Allowlist de licenças compatíveis (sem copyleft), sem wildcards, apenas crates.io e sem advisories/yanked |
| `perf` | `cargo xtask perf` | Roda benchmark `tract` em processo isolado, compara com [budgets.toml](bench/budgets.toml) para o `host` atual (`--update-baseline` / `--allow-relax`) e grava `bench/results/perf/<host-id>.json` [extra] |
| `size` | `cargo xtask size` | Compila `size_probe_tract` release stripped, valida tamanhos contra [budgets.toml](bench/budgets.toml) e imprime top-10 contribuições ao binário [extra] |
| `android` | `cargo xtask android` | Compila `vultus-ffi` para `arm64-v8a` e `armeabi-v7a`, gera AAR release e consumidor mínimo, valida ELF/`tract`/orçamentos [extra] |
| `ios` | `cargo xtask ios` | Compila `vultus-ffi` release para `aarch64-apple-ios` e `aarch64-apple-ios-sim`, gera `VultusFFI.xcframework`, linka consumidor Swift nas duas plataformas e roda XCTest no simulador [extra] |
| `selftest` | `cargo xtask selftest [--slow]` | Verifica em cópia temporária que violações de formatação, lint, teste, `unsafe`, `policy`, `docs`, `models`, `budgets`, `api` e doc são efetivamente reprovadas (`--slow` inclui `S19` e `S20`) |

Use `cargo xtask ci --offline` quando estiver sem acesso à rede para baixar a base de advisories do RustSec.

### Atualizando o snapshot da API pública (`api`)

Toda alteração na API pública de `vultus-core` precisa ficar explícita no diff de [public-api.txt](crates/vultus-core/api/public-api.txt):

1. Após alterar itens públicos de `crates/vultus-core`, rode `cargo xtask api --write`.
2. Revise o `git diff crates/vultus-core/api/public-api.txt` para confirmar que apenas as mudanças pretendidas apareceram (não remova ou quebre contratos sem intenção).
3. Rode `cargo xtask ci` antes de submeter. Note que `RUSTC_BOOTSTRAP=1` é usado **somente** dentro do subcomando `api` para habilitar `--output-format json` na toolchain estável fixada (`1.100.1`), sem depender de `nightly`.

## Requisitos e ADRs

A fonte da verdade dos requisitos do Vultus fica em [requirements.toml](docs/requirements/requirements.toml), [targets.toml](docs/requirements/targets.toml) e [coverage.toml](docs/requirements/coverage.toml), e as decisões arquiteturais ficam em `docs/adr/NNNN-slug.md` (a partir de [0000-template.md](docs/adr/0000-template.md)).

- **IDs imutáveis:** identificadores `REQ-<ÁREA>-<NNN>` nunca são reutilizados. Se um requisito deixar de valer, altere seu `status` para `deferred` (ou crie um novo ID) em vez de reaproveitar o número antigo.
- **Como adicionar ou editar um requisito:**
  1. Edite `docs/requirements/requirements.toml` (e, se aplicável, `targets.toml` / `coverage.toml`) respeitando o formato atômico e os valores permitidos de `kind`, `priority`, `phase`, `verification` e `status`.
  2. Regenere a documentação derivada rodando `cargo xtask docs --write` — **nunca** edite [REQUIREMENTS.md](docs/requirements/REQUIREMENTS.md) manualmente.
  3. Valide com `cargo xtask ci`.
- **Como criar um ADR:** copie [0000-template.md](docs/adr/0000-template.md) para `docs/adr/NNNN-slug.md` usando o próximo número sequencial de 4 dígitos e mantenha a linha `- **Status:** <valor>` dentro de `{Proposto, Aceito, Rejeitado, Substituído, Obsoleto}`.

## Fotos de fixtures (`fetch-fixtures`)

As fotos de `bench/fixtures/faces/*.jpg` não são versionadas (`.gitignore`); só o `PROVENANCE.toml` é. Rode `cargo xtask fetch-fixtures` (ou `--verify`, sem rede) para baixar cada foto do `source_url` e conferir SHA-256, largura e altura. O gate `models` reprova foto rastreada pelo Git ou com hash divergente; foto ausente gera aviso, e vira violação com `VULTUS_REQUIRE_FIXTURES=1` (usado no CI). Os testes que leem as fotos são `#[ignore]` e rodam via `cargo xtask e2e`/`bench-runtime`, que falham se as fotos faltarem.

## Modelos, manifesto e cache (`fetch-models`)

As listas canônicas de licenças ficam em [licenses.toml](models/licenses.toml) (referenciado por [docs/models/README.md](docs/models/README.md)). Pesos binários nunca entram no Git:

1. **Registro ([registry.toml](models/registry.toml)):** audite código, pesos e dados de treino do modelo candidato e derive `classification` conforme [docs/models/README.md](docs/models/README.md).
2. **Manifesto ([manifest.toml](models/manifest.toml)):** adicione o artefato em `[[artifact]]` com `url` HTTPS, `sha256` (64 hex minúsculos) e `size_bytes`. Modelos `red`/`unknown` são proibidos; modelos `yellow` exigem `usage = "internal-poc"` ([ADR-0010](docs/adr/0010-excecao-modelos-yellow-no-poc-interno.md)).
3. **Download verificado:** execute `cargo xtask fetch-models` (ou `--only <id>` / `--verify`) para baixar para `models/cache/<id>/` (ignorado no `.gitignore`) com checagem de tamanho e SHA-256 (inclui binários de runtime em `[[runtime_artifact]]`).
4. **Conversão determinística (derivados):** execute `cargo xtask convert-models` para gerar artefatos declarados com `derived_from` (ex.: BlazeFace `.tflite` → `.onnx` via `uv`) verificando o SHA-256 esperado no manifesto.
5. **Validação e avaliação no host:** rode `cargo xtask ci` (inclui `models` e `budgets`, sem acesso à rede), `cargo xtask bench-runtime` (requer cache preenchido) para gerar `bench/results/T05b/`, `cargo xtask perf` para verificar orçamentos de latência/RSS em `bench/results/perf/` e `cargo xtask size` para verificar tamanho de binário e modelos. Para regenerar os vetores de referência OpenCV (YUV→RGB) via `uv`, rode `cargo xtask gen-yuv-vectors`.

## Android SDK (`:vultus-sdk`) e Demo CameraX + BlazeFace (`:demo`)

A partir de um checkout limpo (sem `vultus-sdk-release.aar` prévio), gere o AAR antes de configurar ou compilar o módulo `:demo` (`android/settings.gradle.kts` só inclui `:demo` quando o AAR existe ou quando uma task `:demo:*` é solicitada). Para habilitar o detector `BlazeFace` na demo interna, provisione localmente o modelo verificado por SHA-256 (ignorado no Git e fora do AAR):

```bash
cargo xtask fetch-models --only blazeface-short-range-tflite
cargo xtask convert-models
bash android/scripts/provision-model.sh

# `cargo xtask android` também roda android/jvm-jni-test/run-storage.sh e run.sh e exige `kotlinc` 2.1.20
# exato (KOTLINC_BIN ou PATH). Download oficial: https://github.com/JetBrains/kotlin/releases/download/v2.1.20/kotlin-compiler-2.1.20.zip
# (SHA-256 a118197b0de55ffab2bc8d5cd03a5e39033cfb53383d6931bc761dec0784891a).
ANDROID_HOME="$HOME/Library/Android/sdk" JAVA_HOME="$HOME/.sdkman/candidates/java/21.0.4-tem" cargo xtask android
ANDROID_HOME="$HOME/Library/Android/sdk" JAVA_HOME="$HOME/.sdkman/candidates/java/21.0.4-tem" cargo xtask android --selftest
ANDROID_HOME="$HOME/Library/Android/sdk" JAVA_HOME="$HOME/.sdkman/candidates/java/21.0.4-tem" gradle -p android :demo:testDebugUnitTest :demo:lintDebug :demo:assembleDebug --no-daemon
JAVA_HOME="$HOME/.sdkman/candidates/java/21.0.4-tem" bash android/jvm-jni-test/run.sh
```

Os códigos de status do cofre ficam em `crates/vultus-ffi/vault-status-codes.txt` (fonte única). O gate `cargo xtask status` (parte do `ci`) compara o arquivo com `VaultStatus.kt` e com `VaultFailure::code`/`from_code`; ao mudar um número, mude os três juntos.

Para listar webcams e alternar o AVD `Vultus_API_35` entre câmera sintética e webcam frontal de forma reversível (sem áudio, câmera traseira desativada e sem apagar dados):

```bash
bash android/scripts/avd-webcam.sh list
bash android/scripts/avd-webcam.sh synthetic
bash android/scripts/avd-webcam.sh webcam <webcamN>
```

Nunca comite `android/local.properties`, `android/demo/ProvisionedModels/` nem caminhos pessoais da máquina nos arquivos versionados.

## iOS XCFramework e Simulador (`VultusSDK`)

Em macOS com Xcode e targets Rust Apple instalados (`rustup target add aarch64-apple-ios aarch64-apple-ios-sim`):

```bash
cargo xtask ios
cargo xtask ios --selftest
```

## Fluxo offline de qualidade facial e verificação 1:1 (PoC — `cargo xtask e2e`)

A prova offline do PoC no host (`BlazeFace` → `eDifFIQA(T)` → `QualityGate`/`AcceptedCapture` → `SFace` → `InMemoryEnrollmentStore` → `VerificationOutcome`) utiliza modelos `yellow` (`sface-2021dec-onnx` e `ediffiqa-tiny-2024jun-onnx`, [ADR-0010](docs/adr/0010-excecao-modelos-yellow-no-poc-interno.md)) restritos ao cache local ignorado em `models/cache/`. O comando `cargo xtask ci` permanece portátil sem exigir pesos `yellow`.

```bash
# 1. Preparação explícita (requer rede apenas para baixar para models/cache/)
cargo xtask fetch-models --only blazeface-short-range-tflite
cargo xtask fetch-models --only sface-2021dec-onnx
cargo xtask fetch-models --only ediffiqa-tiny-2024jun-onnx
cargo xtask fetch-models --only onnxruntime-macos-arm64   # opcional (referência cruzada macOS arm64)
cargo xtask convert-models

# 2. Execução offline reproduzível (sem downloads implícitos; falha com saída != 0 se cache faltar ou houver teste ignorado)
cargo xtask e2e

# 3. Diagnóstico em caso de falha de cache ou integridade
cargo xtask fetch-models --verify
cargo xtask models

# 4. Limpeza do cache local de pesos e artefatos temporários do PoC
rm -rf models/cache/ediffiqa-tiny-2024jun-onnx models/cache/sface-2021dec-onnx
```

Resultados experimentais, atribuição `CC-BY-4.0`, limitações e tempos por estágio estão documentados em [`docs/reports/quality-verification-poc.md`](docs/reports/quality-verification-poc.md).

## Resultado assinado offline (PoC host-only)

A T12 adiciona um protótipo restrito para assinar/verificar um `VerificationOutcome` offline. Prepare dependências uma vez e então execute tudo sem rede:

```bash
cargo fetch
cargo test --offline -p vultus-offline-poc
cargo run --offline -p vultus-offline-poc -- demo
python3 crates/vultus-offline-poc/scripts/verify-vector.py
```

O demo gera chave P-256 efêmera em memória e imprime somente a validade da assinatura, decisão, assurance e status de autorização. A chave pública só entra no trust registry do processo de demonstração; isso não demonstra provisionamento independente. O resultado T10-like permanece `Inconclusive(RequireAdditionalStep)` e `offline_unattested`; assinatura válida nunca concede autorização. O vetor público e a verificação OpenSSL estão em [`docs/specs/offline-result.md`](docs/specs/offline-result.md). Modelo de ameaças e limitações: [`docs/security/offline-threat-model.md`](docs/security/offline-threat-model.md) e [`docs/reports/offline-security-poc.md`](docs/reports/offline-security-poc.md).

Este protótipo não foi executado em aparelho e não implementa Keystore, Keychain/Secure Enclave, atestação, captura íntegra, armazenamento anti-rollback, revogação distribuída ou autorização produtiva. Não use a saída como auditoria de produção.

## Avaliação biométrica de resultados rotulados

A T13 disponibiliza uma avaliação offline e determinística de registros já rotulados. Use a fixture exclusivamente sintética para conferir a instalação e o formato do relatório:

```bash
cargo xtask eval --input bench/eval/synthetic-v1.json --output /tmp/vultus-biometric-eval.json
```

A entrada versionada deve seguir `schema_version: 1`; não inclua imagens, identificadores pessoais ou texto sensível nos metadados. O comando não coleta dados, não usa rede e não executa/calibra modelos ou thresholds do SDK. Fórmulas, populações, regras de limiar, grupos e limites das alegações estão em [`docs/specs/biometric-eval.md`](docs/specs/biometric-eval.md). A fixture sintética comprova o contrato e a aritmética, não desempenho, equidade nem validade de campo.

## Captura automática Android experimental (T16)

A demo Android tem um modo explícito **Captura automática (experimental)** que usa a `AutoCaptureSession` do core (T15) via Kotlin → JNI → Rust. A seleção considera apenas enquadramento e distância estimados pela caixa do BlazeFace (heurística geométrica da demo). Não é qualidade facial, autenticação, cadastro nem prova de vida. Detalhes, limites e evidências: [`docs/reports/android-auto-capture.md`](docs/reports/android-auto-capture.md).

```bash
export ANDROID_HOME="$HOME/Library/Android/sdk" JAVA_HOME="$HOME/.sdkman/candidates/java/21.0.4-tem"
cargo test --offline --locked -p vultus-ffi --test auto_capture_bridge
cargo xtask android && cargo xtask android --selftest
bash android/jvm-jni-test/run.sh            # inclui AutoCaptureJniTest com fixtures externas id01_a/id02_a
gradle -p android :demo:testDebugUnitTest :demo:lintDebug :demo:assembleDebug :demo:assembleDebugAndroidTest --no-daemon
```

Teste instrumentado no AVD `Vultus_API_35` (runner da plataforma, sem dependência Maven; a fixture fica fora do APK e deve ser removida ao final):

```bash
adb -s <serial> install -r android/demo/build/outputs/apk/debug/demo-debug.apk
adb -s <serial> install -r android/demo/build/outputs/apk/androidTest/debug/demo-debug-androidTest.apk
D=/sdcard/Android/data/com.vultus.demo/files/t16
adb -s <serial> shell mkdir -p $D && adb -s <serial> shell chmod 0777 $D
adb -s <serial> push bench/fixtures/faces/id01_a.jpg $D/id01_a.jpg
adb -s <serial> shell am instrument -w -e class com.vultus.demo.AutoCaptureInstrumentedTest com.vultus.demo.test/android.test.InstrumentationTestRunner
adb -s <serial> shell rm -f $D/id01_a.jpg && adb -s <serial> shell rmdir $D && adb -s <serial> uninstall com.vultus.demo.test
```

Informe sempre `-e class`: sem ele, o runner legado varre todo o classpath na thread principal e o processo é encerrado por ANR.
