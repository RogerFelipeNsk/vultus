# Armazenamento persistente e cifrado de templates no Android (T18)

Adaptador Android persistente do contrato `TemplateRepository` da T17 ([template-storage.md](template-storage.md)): Rust → JNI → Kotlin → `AndroidKeyStore`. Formato do template: [template-format.md](template-format.md). Modelo de ameaças: [offline-threat-model.md](../security/offline-threat-model.md) (seção "Chaves e dados relacionados"). Evidências e lacunas: [android-template-storage](../reports/android-template-storage.md).

Requisitos: `REQ-TPL-001`, `REQ-TPL-002`, `REQ-TPL-003` (parcial), `REQ-TPL-004`, `REQ-TPL-005`, `REQ-PRV-003`, `REQ-PRV-004`, `REQ-VER-002`, `REQ-VER-005`, `REQ-LCY-002`, `ADR-0005`, `ADR-0010`.

> **Escopo.** Persistência local com AES-256-GCM e chaves do `AndroidKeyStore`. Não entrega sincronização, rotação de chave, resistência a rollback, atestação de chave nem prova de hardware. O adaptador não autentica o usuário, não autoriza exclusão nem recadastro e não toma decisão biométrica: toda verificação offline continua `OfflineUnattested` e nunca aprova (política T10/T17).

## 1. Arquitetura e fluxo

```
 Consumidor Rust (RepositoryEnrollmentService, T17)           <- só recebe frames e SubjectKey
        │  trait TemplateRepository (create_exclusive / read / delete_all)
        ▼
 AndroidKeystoreRepository  (crates/vultus-ffi/src/android_storage.rs)
   • Template::encode/decode, SubjectKey, TemplateBatch, TemplateSet, read_checked (T17)
   • envelope v1, AAD canônico, limites antes de alocar, validação pós-autenticação
        │  trait VaultBackend  (plano do adaptador confiável)
        ▼
 JniVault ──JNI (byte[] → status ‖ payload; nunca lança exceção)──▶ VaultFacade (Kotlin, internal)
                                                                         │
                                                                         ▼
 AndroidTemplateVault (com.vultus.sdk.storage)  ── KeyProvider ──▶ AndroidKeyStoreProvider
   • arquivos privados em noBackupFilesDir          AES-256-GCM (dados) + HMAC-SHA256 (nomes)
   • DirLock (thread/instância/processo)            chaves não exportáveis, sem texto claro
```

- **Direção das chamadas:** Rust → JNI → Kotlin. Não há callback Kotlin → Rust.
- **Registro:** `AndroidTemplateVault.registerNative()` entrega o vault ao Rust (`nativeVaultRegister`) e devolve um handle opaco. `AndroidKeystoreRepository::from_handle(handle)` cria o repositório no Rust. `releaseNative(handle)` é idempotente.
- **Thread:** chamadas bloqueantes na thread do chamador. Threads criadas pelo Rust são anexadas à JVM durante cada chamada. `TemplateRepository` é `Send + Sync`: o estado mutável fica no Kotlin, sob lock.
- **Exceções:** o Kotlin nunca atravessa exceção para o Rust. Cada método devolve `status ‖ payload` (status `0` = sucesso). Erros inesperados viram `UNKNOWN`. Nenhum texto, nome de classe ou stack trace cruza a fronteira.
- **Buffers:** `byte[]` copiados nos dois sentidos. O plaintext do lote é zerado (`fill(0)`) depois do uso no Rust e no `seal` do Kotlin (melhor esforço: sem `zeroize`, sem `unsafe`; o `byte[]` devolvido por `open` e o coletor de lixo podem deixar cópias).
- **Fronteira de confiança:** o adaptador (`VaultBackend`, `KeyProvider`, `VaultFileOps`) é confiável e fica no plano do integrador. O serviço de alto nível da T17 só aceita frames e `OpaqueSubjectId`. O AAR **não** expõe leitura, escrita nem injeção de plaintext ou templates: o `VaultFacade` é `internal` e só o `registerNative()` o entrega ao Rust.
- **Uso pelo consumidor Rust fora do harness:** `AndroidKeystoreRepository::from_handle` e `from_backend` são API pública do crate `vultus-ffi` e implementam o mesmo trait da T17. O teste `t17_service_runs_over_the_persistent_repository_and_never_approves` (host) usa `RepositoryEnrollmentService<AndroidKeystoreRepository>`. O harness de teste só adiciona fixtures sintéticas e exports JNI do pacote de teste.

## 2. Envelope v1 (big-endian)

```
"VLTE" | env_version u16=1 | schema u16=1 | flags u16=0
| name_len u16 (1..255) | model name | ver_len u16 (1..255) | model version
| dimension u32 (1..4096) | count u8 (1..8)
| iv_len u8=12 | iv(12) | ct_len u32 | ciphertext ‖ tag(16)
```

- Plaintext: `count × (len u32 ‖ Template::encode bytes)`. O formato do template (`VLTT` v1) não muda.
- O arquivo **não guarda o sujeito**. Modelo, dimensão e count ficam em claro (não sensíveis) e são **autenticados** pelo AAD.
- IV de 96 bits gerado pelo provedor no `Cipher.init(ENCRYPT_MODE)` (`setRandomizedEncryptionRequired(true)` rejeita IV do chamador). Tag de 128 bits.
- **Limites antes de alocar:** arquivo ≤ `MAX_ENVELOPE_BYTES` (546 + 8 × (4 + 16 909) + 16 = 135 866 bytes), `count ≤ 8`, `dimension ≤ 4096`, nomes ≤ 255, `ct_len` consistente com o tamanho do arquivo e ≤ limite. O Kotlin recusa arquivos maiores que o limite antes de ler (`TOO_LARGE`).
- **Validação pós-autenticação:** `Template::decode` de cada item, modelo/versão/dimensão iguais ao cabeçalho, sem bytes sobrando, `TemplateSet::new` (homogeneidade) e `read_checked` (rótulo da identidade).
- Versão de envelope, schema ou flags desconhecidos: `UnsupportedVersion`, sem tentar decifrar.

## 3. AAD canônico

Todo campo variável tem prefixo de comprimento `u32` (big-endian), então duas tuplas diferentes nunca geram os mesmos bytes:

```
lp("VLT-TPL-AAD") ‖ lp("template-record") ‖ env_version u16 ‖ schema u16
‖ lp(scope) ‖ lp(subject) ‖ lp(model name) ‖ lp(model version) ‖ dimension u32 ‖ count u8
```

- `scope` = SHA-256 completo (32 bytes) do escopo configurado pelo integrador. O escopo é confiável e vem do Kotlin, nunca do arquivo.
- `subject` = o sujeito **pedido** na operação, nunca o lido do arquivo. Um registro copiado para o nome de outro sujeito não autentica.
- Vetor dourado independente (calculado fora do código, Python `struct`) em `crates/vultus-ffi/tests/android_storage.rs` (`GOLDEN_AAD_HEX`, `GOLDEN_ENVELOPE_HEX`).
- Limite: um adaptador confiável que **reetiqueta de forma consistente** (escreve o registro de A sob o nome de B e também aceita AAD de B) não é detectável aqui. A ligação template↔sujeito depende da chave e do AAD, não de segredo do chamador.

## 4. Chaves e ciclo de vida

| Chave | Algoritmo | Finalidade | Alias |
|---|---|---|---|
| Dados | AES-256-GCM, `BLOCK_MODE_GCM`, `ENCRYPTION_PADDING_NONE`, aleatorização obrigatória | cifrar registros | `vultus.tpl.data.v1.<sha256(scope) hex, 64>` |
| Índice | HMAC-SHA256, `PURPOSE_SIGN` | derivar o nome do arquivo | `vultus.tpl.index.v1.<sha256(scope) hex, 64>` |

- Chaves geradas pelo `AndroidKeyStore`, não exportáveis, sem autenticação do usuário (operação offline sem interação; limite documentado). O digest completo do escopo é usado nos aliases e no diretório.
- Nome do arquivo: `hex(HMAC(index, lp("vultus.tpl.file.v1") ‖ lp(sha256(scope)) ‖ lp(subject)))`. Nenhum identificador em nomes, aliases, índices ou temporários.
- **Estados** (decididos por operação, sem marcador gravado):
  - `NEW`: sem registros e sem chaves. Leitura e exclusão devolvem `NotFound` **sem criar chaves**. O primeiro cadastro provisiona as duas chaves, sob lock exclusivo.
  - `PARTIAL`: sem registros e só uma chave (provisionamento interrompido). Sem dados para perder, a chave que falta é completada.
  - `READY`: as duas chaves existem.
  - `LOST`: **há registros** e falta qualquer uma das duas chaves (dados ou índice), ou o provedor reporta chave invalidada (`KeyPermanentlyInvalidatedException`, `UnrecoverableKeyException`). Toda operação, inclusive a de sujeito ausente, falha com `KEY_LOST` (`ReadFailed`/`WriteFailed`/`DeleteFailed`). Nada é removido, sobrescrito nem recriado. Ausência de chave não é tratada como cofre vazio.
- Chave do índice perdida com registros: sem ela não se acha o arquivo de nenhum sujeito, então "ausente" seria enganoso. Por isso `LOST` vale para as duas chaves.

## 5. Armazenamento, atomicidade e concorrência

- Diretório: `Context.noBackupFilesDir/vultus-templates/<sha256(scope) hex>/`. O `getNoBackupFilesDir()` é excluído do backup automático ([Auto Backup](https://developer.android.com/identity/data/autobackup): arquivos desse diretório "are always excluded even if you try to include them"). O app de teste declara `allowBackup=false` e `dataExtractionRules` que excluem tudo. O app integrador deve fazer o mesmo para os demais domínios.
- Um arquivo por sujeito (o lote inteiro). Criação: escreve `tmp-<aleatório>` (só ciphertext), `fsync`, confere que o registro final não existe e faz `rename` para o nome final, **tudo sob o lock exclusivo do diretório**. `fsync` do diretório é melhor esforço.
- **Por que não `link(2)`:** o plano previa `Os.link` (exclusivo e atômico). No AVD API 35 o `link` do app no `noBackupFilesDir` falha com `EACCES` (SELinux). A diagnose (`phase probe`, `errno=13 EACCES`; `symlink` funciona) está no relatório. O mesmo efeito vem da combinação lock exclusivo + checagem + `rename` atômico.
- **`DirLock`** (um por diretório canônico, compartilhado por todas as instâncias do processo, mais `FileLock` em `.lock` para outros processos). *Compartilhado*: leitura (`load`). *Exclusivo*: criação, recuperação de temporários, provisionamento de chave, comparar-e-excluir. `java.nio` não permite dois canais do mesmo processo travando a mesma região, então há um canal por diretório e os contadores em processo decidem o lock de arquivo. Nenhum caminho aninha lock (a checagem de chaves roda antes de pegar o lock da operação), então não há deadlock; testado com criação, exclusão e novas instâncias (recuperação) concorrentes.
- **Recuperação após interrupção:** ao abrir, sob lock exclusivo, o vault remove `tmp-*` órfãos. Escritores vivos mantêm o lock exclusivo, então a recuperação nunca apaga o temporário de uma escrita em curso. Um registro final é sempre completo (só aparece pelo `rename`). Um arquivo truncado por causa externa é `CorruptRecord` e não é sobrescrito.
- **Exclusão (`delete_all`):** `load` → autentica (AEAD + contagem) → `deleteIfUnchanged(subject, bytes)`. O Kotlin só remove se os bytes atuais forem iguais aos autenticados, sob lock exclusivo. Se o registro mudou no intervalo (outro excluiu e recadastrou o sujeito), a solicitação **para**: `DeleteFailed` com vault `CHANGED`, nada é removido e o novo cadastro permanece íntegro. O Rust **não reinicia** a exclusão contra o novo registro: uma solicitação antiga não pode apagar um cadastro posterior. Remover o novo registro exige uma nova chamada explícita do consumidor (que o autentica e devolve a contagem dele). **Registro que não autentica não é removido** (`DeleteFailed`): a contagem rastreável exige autenticação. A remoção de registro irrecuperável é operação de manutenção futura.
- **Concorrência de `create_exclusive`:** exatamente um vencedor entre threads, instâncias e (via `FileLock`) processos. Os demais recebem `AlreadyExists` sem tocar no registro existente.

## 6. Mapeamento de erros

| `VaultFailure` | Origem | `StorageError` |
|---|---|---|
| `AlreadyExists` | registro já existe | `AlreadyExists` |
| `NotFound` | sujeito sem registro (cofre novo ou sujeito ausente) | `NotFound` |
| `AuthFailed`, `UnsupportedVersion`, `TooLarge`, `Corrupt` | adulteração, contexto divergente, versão desconhecida, tamanho, truncamento | `CorruptRecord` (leitura); `DeleteFailed` (exclusão) |
| `KeyLost`, `KeyUnavailable`, `Io`, `Unknown`, `Changed` | chave perdida/indisponível, arquivo, exceção inesperada, concorrência | `ReadFailed` / `WriteFailed` / `DeleteFailed` conforme a operação |

`StorageError` não mudou (T17 preservada). As categorias do cofre saem **por chamada** em `*_detailed` (`DetailedError`), nunca em estado compartilhado, e nenhuma correção depende delas.

## 7. Autorização, exclusão e limites de apagamento

- **Autorização é da aplicação.** Excluir um sujeito e cadastrá-lo de novo são decisões externas (autenticação forte, `REQ-ENR-006`). `delete_all` não autoriza nada e um cadastro após exclusão é uma operação nova e explícita. Não há autorização biométrica nesta camada.
- **Apagamento:** `File.delete` remove a entrada. Os blocos podem permanecer no armazenamento flash (wear leveling, cópias do sistema de arquivos, snapshots). O texto claro nunca é gravado, então o resíduo é só ciphertext. A chave do cofre continua existindo. Apagamento criptográfico (destruir a chave de escopo) torna os registros ilegíveis, mas é destrutivo e não faz parte do contrato.
- **Descarte em RAM:** limites da T17. `fill(0)` é melhor esforço.

## 8. Rotação, restauração, rollback e aparelho comprometido

- **Rotação de chave:** não implementada. Exige ler cada registro autorizado, recifrar com chave nova e IV novo e só então substituir, com falha de autenticação interrompendo a migração (threat model). Fica como lacuna.
- **Restauração e rollback:** um arquivo antigo restaurado (por backup do dispositivo, cópia ou snapshot) **autentica normalmente** se o escopo, o sujeito e a chave forem os mesmos. Não há contador monotônico nem resistência a rollback, e o emulador não prova isso. Um registro excluído pode reaparecer por restauração do arquivo.
- **Chave invalidada** (troca de bloqueio de tela em chaves com autenticação, reset de fábrica, restauração em outro aparelho): vira `LOST`, sem destruir registros. Recuperar exige autorização externa e novo cadastro.
- **Aparelho comprometido/root:** quem controla o SO pode usar as chaves do app (a chave não sai do `AndroidKeyStore`, mas pode ser usada). O vínculo ao hardware (TEE/StrongBox), a atestação e a política de assurance são outro trabalho. O `KeyInfo` do teste no AVD é só informativo e **não** é prova de hardware (`key_inside_secure_hardware=false` no emulador).

## 9. Dependências e compatibilidade

- Nenhuma dependência nova. Rust: `jni` já existente. Kotlin: apenas APIs da plataforma (`AndroidKeyStore`, `javax.crypto`, `java.io`, `android.system.Os`) e `kotlin-stdlib`. minSdk 24: `HmacSHA256` no Keystore e `KeyGenParameterSpec` exigem API 23; `Os.open/fsync` API 21.
- O harness (exports JNI `com.vultus.storagetest.*`, fixtures sintéticas) existe só sob a feature Cargo `android-storage-harness` (desligada por padrão) e é compilado em diretório de destino separado. `cargo xtask android` falha se o AAR contiver símbolos, strings ou classes do harness.

## 10. Fontes

- [Android Keystore system](https://developer.android.com/privacy-and-security/keystore): extração, material não exportável, `KeyInfo.getSecurityLevel`/`isInsideSecurityHardware`, depende de suporte do hardware.
- [`KeyGenParameterSpec.Builder`](https://developer.android.com/reference/android/security/keystore/KeyGenParameterSpec.Builder): `setRandomizedEncryptionRequired` (IV aleatório do provedor, IV do chamador rejeitado), `setUserAuthenticationRequired`, `setIsStrongBoxBacked`.
- [`Context.getNoBackupFilesDir()`](https://developer.android.com/reference/android/content/Context#getNoBackupFilesDir()) e [Auto Backup](https://developer.android.com/identity/data/autobackup): exclusão do backup automático, `dataExtractionRules`.
- Threat model do repositório e ADR-0005 (template versionado, sem selfie).
