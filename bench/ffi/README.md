# Protótipos FFI no Host (T08 — AC1)

Este diretório contém dois protótipos autônomos e reproduzíveis para comparação objetiva entre **C ABI manual** e **UniFFI (`0.33.0`)** no host executando a mesma operação real da T07 (`vultus-core` + `vultus-infer` `rt-tract`).

## Estrutura e licenças

- [`c_abi_proto/`](c_abi_proto/Cargo.toml): biblioteca compartilhada `cdylib` (`LicenseRef-Proprietary`, sem dependências externas extras além de `vultus-core` e `vultus-infer[rt-tract]`) com header C em [`vultus_c_abi.h`](c_abi_proto/include/vultus_c_abi.h) e drivers executáveis em C (`host/main.c`) e Swift (`host/main.swift`).
- [`uniffi_proto/`](uniffi_proto/Cargo.toml): pacote Cargo autônomo fora de `[workspace.members]` (isolado conforme decisão Q1 da T08) usando `uniffi = "0.33.0"` (**licença `MPL-2.0`**) e `Cargo.lock` próprio fixado, com driver executável em Swift (`host/main.swift`) e geração de bindings Swift/Kotlin via `uniffi-bindgen`.

> O arquivo raiz `deny.toml` é preservado sem `MPL-2.0`: a avaliação do protótipo UniFFI não altera a política de licenças do SDK principal.

## Comandos reproduzíveis no host

```bash
# 1. Compilar ambos os protótipos em release (LTO fat, panic=abort, strip=symbols)
cargo build --manifest-path bench/ffi/c_abi_proto/Cargo.toml --release
cargo build --manifest-path bench/ffi/uniffi_proto/Cargo.toml --release

# 2. Compilar drivers C e Swift da C ABI manual
mkdir -p bench/ffi/out
clang -O2 -I bench/ffi/c_abi_proto/include bench/ffi/c_abi_proto/host/main.c \
  bench/ffi/c_abi_proto/target/release/libvultus_c_abi_proto.dylib \
  -Wl,-rpath,@loader_path/../c_abi_proto/target/release \
  -o bench/ffi/out/c_abi_host_c

swiftc -O -import-objc-header bench/ffi/c_abi_proto/include/vultus_c_abi.h \
  bench/ffi/c_abi_proto/host/main.swift \
  bench/ffi/c_abi_proto/target/release/libvultus_c_abi_proto.dylib \
  -Xlinker -rpath -Xlinker @loader_path/../c_abi_proto/target/release \
  -o bench/ffi/out/c_abi_host_swift

# 3. Gerar bindings UniFFI (Swift e Kotlin) e compilar driver Swift
bench/ffi/uniffi_proto/target/release/uniffi-bindgen generate \
  --library bench/ffi/uniffi_proto/target/release/libvultus_uniffi_proto.dylib \
  --language swift --out-dir bench/ffi/out/uniffi_swift

bench/ffi/uniffi_proto/target/release/uniffi-bindgen generate \
  --library bench/ffi/uniffi_proto/target/release/libvultus_uniffi_proto.dylib \
  --language kotlin --out-dir bench/ffi/out/uniffi_kotlin

swiftc -O \
  -I bench/ffi/out/uniffi_swift \
  -Xcc -fmodule-map-file=bench/ffi/out/uniffi_swift/vultus_uniffi_protoFFI.modulemap \
  bench/ffi/out/uniffi_swift/vultus_uniffi_proto.swift \
  bench/ffi/uniffi_proto/host/main.swift \
  bench/ffi/uniffi_proto/target/release/libvultus_uniffi_proto.dylib \
  -Xlinker -rpath -Xlinker @loader_path/../uniffi_proto/target/release \
  -o bench/ffi/out/uniffi_host_swift
```
