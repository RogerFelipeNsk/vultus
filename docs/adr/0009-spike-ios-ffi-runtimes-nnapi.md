# 0009 — Spike mínimo de iOS no PoC, abordagem de FFI e runtimes considerando fim do NNAPI

- **Status:** Aceito
- **Decidido por:** RogerFelipeNsk, 2026-12-15 — Opção B, conforme recomendação.
- **Data:** 2026-12-15

## Contexto

Conforme `docs/plans/plan.md` (§3, §4, §7, §15, §16) e a revisão em `docs/plans/plan-revised.md` (L3, L4, A3), o roadmap inicial deixava a integração iOS apenas para a fase Beta, postergando a validação de que o core Rust e a camada de inferência compilam e executam em ambos os alvos móveis principais.

Adicionalmente, faltava listar objetivamente a abordagem de FFI (UniFFI vs. C ABI manual) e os runtimes de inferência candidatos (`ONNX Runtime`, `LiteRT`, `ncnn`, `tract`), levando em conta que o NNAPI foi descontinuado a partir do Android 15 e não pode ser tratado como caminho principal de aceleração futura.

## Opções consideradas

### Opção A — Validar apenas Android no PoC/MVP com C ABI manual ad-hoc e postergar iOS para o Beta
- **Prós:** reduz escopo imediato das primeiras semanas do PoC.
- **Contras:** mantém sem validação a portabilidade do core Rust, do runtime de inferência e dos custos de build/FFI para iOS até uma fase tardia; C ABI manual exige manutenção manual de headers, bindings Swift/Kotlin e gerenciamento de memória propenso a erro.

### Opção B — Executar spike mínimo de iOS no PoC (compilação do core + inferência de um modelo, sem UI) e escolher FFI/runtime via benchmark comparativo
- **Prós:** valida cedo a portabilidade de toolchain Rust (`aarch64-apple-ios`) e runtime em iOS a baixo custo; permite comparar `UniFFI` (bindings idiomáticos gerados para Kotlin/Swift) contra `C ABI` manual (controle fino e zero overhead em buffers de frame) ainda no PoC; avalia `ONNX Runtime`, `LiteRT`, `ncnn` e `tract` considerando delegação GPU/NPU moderna (Vulkan/OpenCL/QNN/CoreML/Metal) após a descontinuação do NNAPI no Android 15.
- **Contras:** exige ambiente macOS/Xcode para validação do spike iOS no PoC e pequeno investimento inicial de prototipação de FFI.

## Recomendação

Adotar a **Opção B**: incluir no PoC um spike mínimo de iOS (sem UI, compilando `vultus-core` e executando inferência de um modelo via `AVFoundation`/fixture), avaliar `UniFFI` vs. `C ABI` híbrida (ex.: contrato de controle em UniFFI ou C ABI enxuta com passagem eficiente de buffers de frame) e comparar os runtimes candidatos (`ONNX Runtime`, `LiteRT`, `ncnn`, `tract`) sem depender do NNAPI como acelerador estratégico.

## Consequências

- Reduz drasticamente o risco de surpresas arquiteturais na expansão para iOS, React Native, Flutter e Expo.
- Mantém o Android como plataforma piloto principal para captura nativa e UX do MVP, sem deixar o iOS completamente às cegas até o Beta.
- Exige definição explícita da abstração de runtime (`Model Layer`) suportando CPU como fallback universal e delegates atuais por plataforma.

## Requisitos afetados

- `REQ-PLT-004`, `REQ-PLT-005`
- `REQ-MOD-001`, `REQ-MOD-002`, `REQ-MOD-003`

---

## Decisão de FFI na T08 (2026-12-16)

Em cumprimento ao `REQ-PLT-005` e ao plano da T08, executamos dois protótipos comparativos no host (`Apple M1 Pro`, `rustc 1.100.1`, release `lto = "fat"`): [`bench/ffi/c_abi_proto`](../../bench/ffi/c_abi_proto/Cargo.toml) (C ABI manual com header C consumido em C e Swift) e [`bench/ffi/uniffi_proto`](../../bench/ffi/uniffi_proto/Cargo.toml) (`uniffi 0.33.0` gerando bindings Swift e Kotlin/JNA), ambos chamando o pipeline real da T07 (`FrameRef` + `vultus-infer` `rt-tract`) sobre o mesmo payload `1280×720 NV21` (`1 382 400 B`) e a fixture real `id01_a.jpg` (`400×614`), detalhados em [docs/reports/ffi-android.md](../reports/ffi-android.md).

### Evidências comparativas registradas

- **Equivalência funcional e de erros:** ambos os protótipos produziram saídas idênticas bit a bit (`tensor_digest = 0xcfcbe4e567011dd9`, `faces = 1`, `conf = 0.9811`, `emb_digest = 0x5047b98b697dc951`) e códigos de erro tipados equivalentes (`1001` `VLT_INVALID_FRAME`, `5001` `VLT_INFERENCE_FAILED`).
- **Cópias e latência no host (`1280×720 NV21`, `preprocess_frame`):** C ABI manual em C (`p50 = 410.00 µs`) e em Swift (`p50 = 398.79 µs`, `0` cópias de buffer na fronteira) versus UniFFI em Swift (`p50 = 3446.83 µs`, `p95 = 3524.08 µs`, `~8.6×` mais lento por exigir serialização/cópia de `Data` via `RustBuffer` -> `Vec<u8>`). No pipeline completo `analyze_frame` com `BlazeFace`, o overhead de cópia representou `+2.81 ms` (`2.66 ms` C ABI vs. `5.47 ms` UniFFI).
- **Licença e dependências:** `uniffi 0.33.0` usa licença **`MPL-2.0`** (fora da allowlist sem copyleft de `deny.toml`) e obriga os consumidores Android a incluir `net.java.dev.jna:jna` (`1 912` linhas de Kotlin gerado via JNA). A ponte manual **JNI (`jni 0.22.5`, `MIT OR Apache-2.0`) + C ABI enxuta** opera com **zero dependências externas no AAR** além de `kotlin-stdlib`, passagem **zero-copy** via `ByteBuffer.allocateDirect` (`GetDirectBufferAddress`) no Android e ponteiros emprestados em Swift/C no iOS, e menor binário nativo.

### Escolha adotada para o SDK

Adotar **C ABI manual + camada Kotlin/JNI direta (`crates/vultus-ffi`)** para o núcleo de alto volume (`FrameRef` zero-copy e inferência `tract`), descartando UniFFI no caminho principal do SDK pelos custos de cópia em frames, pela dependência de JNA no Android e pela incompatibilidade da licença `MPL-2.0` com a política atual de `deny.toml`. O wrapper Kotlin (`com.vultus.sdk`) e a C ABI (`vultus_ffi.h`) mantêm a superfície mínima necessária e isolam `unsafe` exclusivamente na fronteira FFI com invariantes documentados e zero retenção de buffers.
