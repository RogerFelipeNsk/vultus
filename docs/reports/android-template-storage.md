# Relatório: persistência cifrada de templates no Android (T18)

**Data:** 2026-12-19\
**Escopo:** adaptador persistente do contrato `TemplateRepository` (T17) para Android: Rust ↔ JNI ↔ Kotlin ↔ `AndroidKeyStore` (AES-256-GCM). Especificação: [android-template-storage](../specs/android-template-storage.md). Contrato base: [template-storage](../specs/template-storage.md).\
**Ambiente:** host macOS arm64 (`rustc 1.100.1`, Gradle 8.13, JDK 21 para o Gradle, JDK 25 para o `java` do teste JVM, `kotlinc` 2.0.21). AVD `Vultus_API_35`, `emulator-5554`, ABI `arm64-v8a`, API 35.

> **Não concluído (lacunas de produção):** rotação de chave, resistência a rollback, atestação de chave, prova de TEE/StrongBox (no emulador `key_inside_secure_hardware=false`), exclusão de registro que não autentica, sincronização, autorização de exclusão/recadastro (é da aplicação), teste em aparelho físico e revisão independente de criptografia móvel. Este relatório não declara persistência móvel de produção, proteção contra aparelho comprometido nem o MVP.

## 1. Evidências por camada

| Camada | Comando | Resultado |
|---|---|---|
| Rust (host), envelope, AAD, limites, contrato T17, consumidor | `cargo test -p vultus-ffi --all-features --offline --locked --test android_storage` | `16 passed; 0 failed` |
| Rust ↔ JNI ↔ Kotlin (host), vault real do AAR + chave JCE | `android/jvm-jni-test/run-storage.sh` | `VaultJniHostTest: 108 verificações, todas passaram` (7 grupos) |
| AndroidKeyStore real (AVD), 3 processos | `android/storage-test/run-avd.sh` | fases 1/2/3 `PASS` (76 + 10 + 19 verificações), `storage-test AVD: OK` |
| JVM/JNI legado (T07/T16) | `android/jvm-jni-test/run.sh` | `JVM_JNI_TEST_OK`, `DEMO_ADAPTER_JNI_OK`, `AUTO_CAPTURE_JNI_OK` |
| AAR, símbolos, orçamentos, ELF, consumidor | `CARGO_NET_OFFLINE=true cargo xtask android` | `Android build, consumer sample, ELF & budgets: OK` |
| Selftest negativo do gate | `cargo xtask android --selftest` | N1–N7 `PASS` (N5–N7 novos: harness no `.so`, classe de teste, cofre ausente) |
| Gradle: testes e lint | `gradle :vultus-sdk:testReleaseUnitTest :vultus-sdk:lintRelease :storage-test:lintDebug :demo:testDebugUnitTest :demo:lintDebug --offline` | `BUILD SUCCESSFUL` |
| CI | `CARGO_NET_OFFLINE=true cargo xtask ci` | ver SUBMISSION |

### 1.1 Rust (host): contrato e formato

Arquivo: `crates/vultus-ffi/tests/android_storage.rs`. Usa um **modelo de vault de teste** (`ModelVault`): imita a semântica do AEAD (tag chaveada sobre `aad ‖ iv ‖ ciphertext`, IV gerado pelo "provedor", `commit` exclusivo, comparar-e-excluir). Não é criptografia e não é empacotado. A criptografia real é provada nas camadas seguintes.

- Vetores dourados independentes (Python `struct`): `GOLDEN_AAD_HEX` e `GOLDEN_ENVELOPE_HEX`, também ligados ao parser (`aad_and_envelope_match_independent_golden_vectors`).
- AAD sem ambiguidade (`aad_is_unambiguous_across_field_boundaries`): mover bytes entre campos vizinhos e variar escopo, sujeito, modelo, versão, dimensão ou count muda o AAD.
- Todo flip de um byte do arquivo (cabeçalho, IV, ciphertext, tag) é rejeitado como `CorruptRecord`. Registro copiado para outro sujeito, outro escopo, truncado, estendido, versão desconhecida, `ct_len` absurdo, arquivo acima do limite: erro tipado sem decifrar (`tampering_and_context_mismatch_never_yield_a_set`, `unknown_versions_and_oversized_fields_are_rejected_without_decryption`).
- Pós-autenticação: modelo diferente do cabeçalho, count maior que os itens e bytes sobrando são `Corrupt` (`header_claims_must_match_the_authenticated_plaintext`).
- Contrato T17 (A/B isolados, lote 1 e 8, duplicidade, ausente, exclusão de A preservando B, `NotFound` repetido), reabertura por novo repositório, 16 threads sobre repositórios distintos com um vencedor.
- Falhas: sem estado parcial nem sobrescrita; chave perdida não vira "vazio" e preserva registros; exclusão recusa registro inautêntico; a exclusão **para** com `DeleteFailed`/`Changed` quando o registro foi recriado depois da autenticação (corrida determinística), não apaga o novo lote de 5 templates (confere bytes e leitura íntegra) e só uma nova chamada explícita o remove, com a contagem dele (`delete_stops_when_the_record_was_recreated_after_authentication`).
- Privacidade: arquivo sem `VLTT`, sem o sujeito e sem os floats do template; `Debug`/`Display` sem identificadores.
- Consumidor: `RepositoryEnrollmentService<AndroidKeystoreRepository>` cadastra A/B, rejeita duplicidade, verifica genuíno e cruzado sem aprovar (`OfflineUnattested`), reabre o repositório sobre o mesmo cofre, exclui A e recusa o registro adulterado sem gerar relatório nem comparação.

### 1.2 Host JVM/JNI (Rust real + Kotlin real + JCE)

Arquivo: `android/jvm-jni-test/VaultJniHostTest.kt`. Usa o `libvultus_ffi` construído com a feature de teste `android-storage-harness` (diretório de destino separado `target/storage-harness`), as classes Kotlin do **AAR entregue** e um `JceKeyProvider` (AES-GCM e HMAC em memória) só no diretório de teste.

- Contrato, reabertura e exclusão: A (1) e B (8) com impressão digital do conteúdo; a duplicidade não altera A; os nomes dos arquivos são iguais a um HMAC calculado de forma independente no teste (`expectedName`); nenhum nome contém o sujeito; o arquivo começa com `VLTE`, sem `VLTT` nem identidade; segunda instância (objetos novos) lê o mesmo; exclusão em uma instância vale na outra; `removed` 1 e 8; handle liberado falha com segurança.
- Concorrência: 16 threads (1 vencedor, 15 duplicidades, lote inteiro íntegro) e duas instâncias com 8 threads cada (1 vencedor no total).
- Interações sem deadlock: 12 threads criando/excluindo o mesmo sujeito e abrindo novas instâncias (recuperação de temporários) ao mesmo tempo; 75 registros independentes continuam íntegros.
- Falhas e adulteração: chave indisponível no cadastro (`[5, 5]`), sem arquivo novo, sem temporário; **escrita interrompida na metade** (`NioFileOps.failMidWrite`): `WriteFailed/IO`, sem registro parcial, sem temporário, A intacto; exceção inesperada vira falha genérica e nada do texto (`SENSITIVE_TEST_789`) chega a stdout/stderr; flips de tag/ciphertext/cabeçalho, versão desconhecida, registro incompleto, arquivo vazio, tamanho excessivo, bytes sobrando, registro de A com o nome de B, escopo diferente (diretório diferente); exclusão recusa registro inautêntico e o mantém; consumidor Rust cadastra, verifica (Match, sem aprovação, `OfflineUnattested`) e não verifica registro adulterado.
- Ciclo de chaves: cofre novo não cria chave em leitura nem em exclusão; o primeiro cadastro provisiona `DATA` e `INDEX`; para **cada** chave perdida com registros: leitura, ausência, cadastro e exclusão falham com `KEY_LOST`, a chave **não** é recriada, os arquivos ficam byte a byte iguais, a reabertura detecta o mesmo e, restaurada a chave, os dados voltam.
- Temporário órfão (`tmp-*`) removido na abertura sem afetar o registro final. `stdout`/`stderr` sem identidade nem `VLTT`.

### 1.3 AVD com AndroidKeyStore real

Autorização: MSG-005. Pacote isolado `com.vultus.storagetest` (um só APK com a instrumentação), escopo `vultus-t18-test-<epoch>-<aleatório>`, chaves de ambas as finalidades exclusivas do teste, sem câmera, rede, wipe nem reinício do AVD. O script confirma nome (`Vultus_API_35`), serial, ABI (`arm64-v8a`) e a ausência do pacote antes de instalar (`adb install -t`, sem `-r`).

```
$ android/storage-test/run-avd.sh
serial=emulator-5554 avd=Vultus_API_35 abi=arm64-v8a api=35
pacotes com.vultus* antes: package:com.vultus.demo
== Fase 1   checks=76  key_inside_secure_hardware=false  result=PASS
processo com.vultus.storagetest encerrado (pidof vazio)
== Fase 2   checks=10  result=PASS
processo com.vultus.storagetest encerrado (pidof vazio)
== Fase 3   checks=19  result=PASS
logcat sem identificadores, VLTT ou marcadores sensíveis   (43 linhas analisadas)
storage-test AVD: OK
== Limpeza   cleanup=done  result=PASS   pacote com.vultus.storagetest removido
pacotes com.vultus* depois: package:com.vultus.demo
```

- Fase 1 (`AndroidKeyStore` real): as duas chaves só aparecem no primeiro cadastro (`keysPresent == (false,false)` antes e `(true,true)` depois); A (1) e B (8) isolados; duplicidade; 16 threads e duas instâncias; criar/excluir/recuperar sem deadlock; falha de chave sem escrita parcial nem sobrescrita; adulteração, versão desconhecida, registro incompleto, tamanho excessivo e contexto divergente contra o **AES-GCM da plataforma**; exclusão recusa inautêntico; consumidor Rust (Match, sem aprovação); perda da **chave de índice** em escopo descartável (`deleteEntry` só do alias de teste): `KEY_LOST`, registros preservados, chave não recriada, reabertura detecta; varredura do diretório de dados sem sujeito nem `VLTT`. Deixa A e B persistidos.
- Fase 2 (processo novo, depois do `force-stop` com `pidof` vazio): mesmos arquivos, mesmas impressões digitais de A e B, duplicidade, exclusão de A, B preservado.
- Fase 3 (outro processo novo): A ausente, B presente e igual; varredura do diretório sem sujeito nem `VLTT`.
- Limpeza (também em falha, por `trap` e `cleanup`): remove diretórios e aliases `DATA` e `INDEX` **só dos dois escopos do teste**, confere `keysPresent == (false,false)` e desinstala `com.vultus.storagetest`. `com.vultus.demo` permaneceu instalado e não foi tocado. **O script só imprime `storage-test AVD: OK` e só sai com 0 depois de provar a limpeza:** a instrumentação reportou `cleanup=done` e `result=PASS`, o `uninstall` reportou `Success` e uma consulta `pm` **válida** (lista `package:android`) mostra o pacote ausente e o estado de `com.vultus.demo` inalterado. Falha de consulta `pm` nunca vale como "pacote ausente" (a pré-checagem aborta com `exit 2`); limpeza ou desinstalação falha, ou não comprovada, dá status diferente de zero. Alvo, ABI e ausência do pacote são reconfirmados imediatamente antes de `adb install`. O logcat é filtrado pelo UID do pacote de teste (`logcat --uid`), sem captura global.
- Prova sem dispositivo (`android/storage-test/sim-test.sh`, com `fake-adb.sh`): sucesso só depois da limpeza comprovada (ordem das linhas conferida), falha de `pm` na pré-checagem (nada é instalado), pacote já instalado (aborta sem substituir), falha de `pm` na limpeza, falha da limpeza das chaves, falha de desinstalação, `com.vultus.demo` alterada, fase com falha (a limpeza roda e o resultado é falha) e AVD divergente (aborta sem instalar): 12 `PASS`.
- Prova de que exceção de worker reprova (R2): o estresse aguarda todos os `Future`s sob prazo global, contabiliza todas as operações (`completed == workers × rounds`), propaga exceção de worker como falha e sempre faz `shutdownNow`. Com `VULTUS_INJECT_WORKER_FAILURE=1` (AVD, `-e inject_worker_failure true`) a fase 1 reprova com `worker falhou: IllegalStateException`, a limpeza é comprovada e o script sai com 0 só porque a falha era a expectativa. No host: `android/jvm-jni-test/run-storage.sh --prove-worker-failure` (propriedade `-Dvultus.inject.workerFailure=true`) → `ok: exceção simulada de worker reprovou a prova`.
- **Diagnóstico `link(2)`** (`phase probe`, no pacote de teste): `Os.link` no `noBackupFilesDir` devolve `errno=13 EACCES`; `Os.symlink` funciona. Por isso a publicação atômica usa lock exclusivo + checagem + `rename` (spec §5) e não `link`. A primeira tentativa do AVD falhou exatamente aqui (`WriteFailed`/`IO`) antes do ajuste.
- Informativo (não é asserção): `KeyInfo.isInsideSecureHardware()` = `false` no emulador. Nada aqui comprova TEE, StrongBox, atestação ou resistência a rollback.

### 1.4 AAR e gates

- `cargo xtask android`: `libvultus_ffi.so` exporta `Java_com_vultus_sdk_VultusNative_nativeVaultRegister` e `nativeVaultRelease` (obrigatórios no gate agora). Nenhum marcador do harness no `.so` (`storagetest`, `storage_harness`, `synthetic-embedder`, `synthetic-quality`, `android-storage-harness`: 0 ocorrências nos dois ABIs) nem classe de teste (`JceKeyProvider`, `NioFileOps`, `Harness`, `StorageInstrumentation`) no `classes.jar`. O gate exige as classes do cofre. O selftest mostra o gate reprovando AAR adulterado (N5, N6, N7).
- O harness é compilado com `CARGO_TARGET_DIR` próprio (`target/storage-harness`, `target/storage-test/cargo`), nunca no diretório que alimenta o AAR.

## 2. Regressão negativa em cópia temporária

Cópia `rsync` do repositório para `/tmp/t18mut` (sem tocar no original), mutando só `AndroidTemplateVault.kt` (os controles criptográficos ficam intactos), rebuild do AAR e `run-storage.sh`:

| Mutação | Resultado |
|---|---|
| M1: remover a checagem de existência (sobrescrita silenciosa) | `FALHOU: duplicidade devolve AlreadyExists (obtido=0 esperado=1)` |
| M2: publicar não atomicamente (escrever direto no arquivo final) | `FALHOU: escrita interrompida não deixa registro parcial (obtido=3 esperado=2)` |
| M3: exclusão remove todos os registros (isolamento) | `FALHOU: B preservado (obtido=[2, 2, 0, 0, 0] esperado=[0, 0, 8, 2, 1222827534])` |
| versão íntegra | 108 verificações, todas passaram |

## 2b. Cobertura do status do cofre (T18b)

- Fonte única: `crates/vultus-ffi/vault-status-codes.txt`. O gate `status` do `cargo xtask ci` compara o arquivo com `VaultStatus.kt` e com `VaultFailure::code`/`from_code` (falha se faltar bloco, constante ou entrada). Selftest S22 (Kotlin) e S23 (`from_code`) provam a reprovação.
- Teste Rust sem JDK/NDK: `tests/vault_status.rs` (ida e volta de todos os códigos, byte desconhecido → `Unknown`) e `status_tests` em `android_storage.rs` (`split_status` com cada byte, payload vazio, byte desconhecido; `KeyLost` passa pelo byte de status e sai como `ReadFailed`/`WriteFailed`/`DeleteFailed`, nunca `NotFound`).
- `cargo xtask android` roda `run-storage.sh` e `run.sh` e exige `kotlinc` 2.1.20 (erro acionável; caso N8 no `--selftest`). O job `android` do workflow instala esse `kotlinc` com SHA-256 verificado.

## 3. Reprodução

```bash
export JAVA_HOME=$HOME/.sdkman/candidates/java/21.0.4-tem   # Gradle/AGP exigem JDK 17 ou 21
export CARGO_NET_OFFLINE=true
cargo xtask android                       # AAR + símbolos + orçamentos (2 ABIs)
cargo xtask android --selftest
cargo test -p vultus-ffi --all-features --offline --locked --test android_storage
android/jvm-jni-test/run-storage.sh       # host: Rust + JNI + Kotlin + JCE
android/jvm-jni-test/run.sh               # JVM/JNI legado
android/storage-test/run-avd.sh           # AVD ativo: instala, prova, limpa e desinstala o pacote isolado
android/storage-test/sim-test.sh          # sem dispositivo: falhas de pm/limpeza/desinstalação
android/jvm-jni-test/run-storage.sh --prove-worker-failure
VULTUS_INJECT_WORKER_FAILURE=1 android/storage-test/run-avd.sh   # a exceção simulada deve reprovar
cargo xtask ci
```

Pré-condições do AVD: `Vultus_API_35` ativo em `emulator-5554` (`VULTUS_AVD_SERIAL`/`VULTUS_AVD_NAME` mudam o alvo), ABI `arm64-v8a`, pacote `com.vultus.storagetest` ausente (o script aborta se existir ou se a consulta `pm` falhar). Targets Rust `aarch64-linux-android` e `armv7-linux-androideabi` e NDK instalados.

## 4. Lacunas de produção

- **Rollback e restauração:** um arquivo antigo restaurado autentica. Sem contador monotônico.
- **Rotação de chave** e migração de envelope.
- **Chave sem autenticação do usuário**, sem atestação e sem exigir hardware (`setIsStrongBoxBacked` não usado). Nível de segurança depende do aparelho; o emulador não prova nada.
- **Exclusão de registro inautêntico** (corrompido ou de chave perdida) só por operação de manutenção futura. O apagamento em flash não é garantido (ver spec §7).
- **Reetiquetagem consistente** por adaptador confiável não é detectável.
- **Autorização** de exclusão e recadastro é da aplicação (`REQ-ENR-006`).
- `fsync` de diretório é melhor esforço. Zeroização de memória é melhor esforço.
- Sem teste em aparelho físico, sem `StrongBox`, sem backup/restore real (apenas a configuração de exclusão).

## Revisão independente da T18

O script filtra o logcat no dispositivo pelo UID confirmado de com.vultus.storagetest. O teste negativo exige a exceção simulada específica na fase 1 e limpeza comprovada. A simulação também cobre a falha de instalação quando outro processo acaba de instalar o pacote. O script só inicia a instrumentação e a remoção após confirmar sua própria instalação. As simulações e as execuções negativa e positiva no Vultus_API_35 passaram na revisão. Após cada execução, a consulta de pacotes confirmou que apenas a demo original permaneceu entre os aplicativos Vultus.
