# Repositório de templates e operação offline em memória (T17)

Especifica o contrato substituível de armazenamento de templates (`vultus_core::storage`) e o consumidor de alto nível (`vultus_infer::storage`) para o fluxo 1:1 offline (`REQ-TPL-001`, `REQ-TPL-004`, `REQ-TPL-005`, `REQ-VER-002`, `REQ-VER-005`, `REQ-ENR-004`, `REQ-LCY-001`, `REQ-LCY-002`, [ADR-0005](../adr/0005-template-versionado-selfie-e-novo-enrollment.md)). Formato do template: [template-format.md](template-format.md).

> **Escopo desta etapa:** dados somente em RAM. Esta etapa **não** entrega persistência móvel, proteção em repouso (`REQ-TPL-002`/`REQ-TPL-003`), sincronização (`REQ-LCY-004`), nem o MVP.

## 1. Dois planos de confiança

| Plano | Tipo | Aceita | Quem usa |
|---|---|---|---|
| Adaptador confiável (core) | `TemplateRepository` | `SubjectKey`, `TemplateBatch` (de `Template`), devolve `TemplateSet` | integrador que implementa/injeta o armazenamento |
| Consumidor de alto nível (infer) | `RepositoryEnrollmentService<R>` | frames e `OpaqueSubjectId` | aplicação |

O serviço não tem entrada de bytes, `Template`, contexto PAD/risco nem aprovação. Os templates só nascem de `evaluate_capture_and_extract`. A verificação reutiliza o mesmo núcleo (`verify_against_enrolled`) de `InMemoryEnrollmentStore`, que permanece intacto (contexto fixo `OfflineUnattested`, sem PAD/risco; nunca aprova).

O adaptador é **confiável**. O consumidor revalida estrutura, homogeneidade de modelo/dimensão/formato e que o rótulo da identidade do conjunto é igual ao solicitado (`SubjectMismatch`). Um adaptador que reetiqueta de forma consistente um registro válido sob outra identidade **não é detectável** nesta versão. A ligação íntegra template↔sujeito exige cifra autenticada com a identidade como dado associado e chaves no Android Keystore / iOS Secure Enclave (trabalho futuro de adaptador persistente).

## 2. Interface

```rust
pub trait TemplateRepository: Send + Sync {
    fn create_exclusive(&self, subject: &SubjectKey, batch: TemplateBatch) -> Result<(), StorageError>;
    fn read(&self, subject: &SubjectKey) -> Result<TemplateSet, StorageError>;
    fn delete_all(&self, subject: &SubjectKey) -> Result<DeletionReceipt, StorageError>;
}
```

- `SubjectKey`: `1..=128` bytes de `[A-Za-z0-9._:-]`, `Debug` redigido. Use identificador opaco, nunca dado pessoal.
- `TemplateBatch`: `1..=MAX_BATCH_TEMPLATES` (8, limite do protótipo), mesmo modelo/versão, dimensão e formato. Validado antes de tocar o repositório.
- `create_exclusive`: tudo ou nada. Falha com `AlreadyExists` sem alterar o registro existente. Sob concorrência, exatamente uma criação vence.
- `read`: só o registro da identidade ou `NotFound`. Sem fallback. `read_checked` valida o rótulo.
- `delete_all`: remove todos os templates da identidade. Devolve `DeletionReceipt { removed }` (apenas a contagem). Identidade ausente retorna `NotFound` e não altera outros registros.
- Não existem listagem, busca 1:N, sobrescrita nem recadastro implícito.
- `StorageError` (`non_exhaustive`, `Copy`): `InvalidIdentity`, `EmptyBatch`, `BatchTooLarge`, `IncompatibleModel|Dimension|Format`, `AlreadyExists`, `NotFound`, `CorruptRecord`, `SubjectMismatch`, `ReadFailed`, `WriteFailed`, `DeleteFailed`. Nenhum carrega identidade, bytes ou vetores. `RepositoryError` (infer) encadeia `source()` apenas para esses erros e para `Error` do core.
- `InMemoryTemplateRepository`: referência volátil (`Mutex<BTreeMap>`). Há também `impl TemplateRepository for Arc<R>` para compartilhar uma instância.

## 3. Autorização é da aplicação

O contrato **não infere autorização**. Chamar `delete_all`/`delete_subject` não prova que o ator pode excluir, e uma exclusão bem-sucedida não autoriza novo cadastro. A aplicação deve:

1. autenticar/autorizar o ator (sessão, verificação biométrica positiva ou prova externa, conforme `REQ-ENR-006`) **antes** de excluir um sujeito;
2. decidir de forma explícita, depois da exclusão, se a mesma identidade pode ser cadastrada de novo. `enroll` sobre identidade existente sempre falha com `AlreadyExists`.

## 4. Política de comparação 1:1 e limites

- O repositório guarda até 8 templates por identidade (lote inicial atômico). O serviço de alto nível verifica **somente** identidades com exatamente um template.
- Um registro com mais de um template **não pode ser verificado nesta versão**: `RepositoryError::UnsupportedTemplateCount { count }`, antes de capturar a sonda e sem comparação. Não há max, média nem "qualquer um". A política de agregação depende de calibração e de decisão de produto.
- Modelo ou versão diferentes entre template e embedder resultam em `ModelMismatch`. Dimensão diferente resulta em `DimensionMismatch` (`vultus_core::template::compare`). Nunca resultam em aprovação.
- Identidade ausente: `NotFound`, zero comparações, sem busca em outras identidades.

## 5. Memória, privacidade e descarte

- Só RAM. Sem gravação em disco, rede ou criptografia própria. Selfie, frame e imagem não são retidos (`ADR-0005`).
- `Debug`/`Display` dos tipos novos mostram apenas contagens, modelo e dimensão. Nenhum valor de embedding, byte do template ou identidade (testes com sentinelas, inclusive em cadeias `source()`).
- O descarte em memória é limitado: `Drop` libera, mas não zera. Cópias podem permanecer em páginas do alocador, swap ou core dump. Sem `zeroize` (não há dependência nova). `Debug` de `Template`, `SessionId` e `OpaqueSubjectId` é redigido (formato, modelo e dimensão; sem vetor, sessão ou identidade), então `VerificationReport`, `VerificationOutcome` e `set.templates()` podem ser formatados sem expor esses valores. Os campos continuam acessíveis (`as_str`, `embedding()`), então o integrador ainda pode vazar esses dados por código próprio. `Display` de `OpaqueSubjectId` (T10) não foi alterado e imprime a identidade.
- **Texto livre não confiável:** mensagens de detectores, avaliadores e extratores são tratadas como não confiáveis. `RepositoryError` mantém o `ErrorCode` estável e troca o texto por mensagem fixa, inclusive em `source()`, no cadastro e na verificação (`free_text_of_inference_failures_is_scrubbed_on_enroll_and_verify_keeping_the_code`). As funções legadas de `pipeline` (`evaluate_capture_and_extract`, `InMemoryEnrollmentStore`) não mudaram e continuam devolvendo o texto original. A categoria `InferenceErrorKind` já é perdida na conversão da T10 para `Error`; permanece o código `InferenceFailed`.
- Persistência cifrada futura: AEAD com identidade como dado associado, chaves no Keystore/Secure Enclave, anti-rollback e exclusão criptográfica ficam para o adaptador persistente.

## 6. Exemplo de integrador

Compilável e executado como doctest em `crates/vultus-infer/src/storage.rs` (`cargo test -p vultus-infer --features rt-tract --doc storage`). Trecho essencial:

```rust
let service = RepositoryEnrollmentService::new(InMemoryTemplateRepository::new());
let alice = OpaqueSubjectId::new("subject-a")?;
service.enroll(&alice, &detector, &quality, &embedder, &frame, &gate)?;
let report = service.verify_1to1(&alice, &detector, &quality, &embedder, &probe,
    &policy, SessionId::new("session-1")?, &EvidencePolicy::default())?;
assert!(!report.outcome.decision().is_approved()); // offline sem PAD/risco nunca aprova
// A aplicação autoriza antes de excluir ou recadastrar:
service.delete_subject(&alice)?;
```

O exemplo do core (`crates/vultus-core/src/storage.rs`) usa o repositório diretamente com templates sintéticos.
Para outro armazenamento, implemente `TemplateRepository` e passe-o a `RepositoryEnrollmentService::new`. O teste `independent_adapter_satisfies_same_contract` roda a mesma suíte de contrato em um adaptador independente.

## 7. Matriz requisito / evidência / lacuna

| Requisito | Evidência | Lacuna |
|---|---|---|
| `REQ-TPL-001` camada abstrata | trait `TemplateRepository`; `contract_works_through_trait_object`; `independent_adapter_satisfies_same_contract` (contrato); `crates/vultus-infer/tests/template_storage.rs` com `Arc<Shim>` (fluxo) | Sem repositório persistente padrão |
| `REQ-TPL-002/003` AEAD e chaves | nenhuma | **Não atendido**: só RAM, sem cifra, sem Keystore/Enclave |
| `REQ-TPL-004` versionamento/compatibilidade | `batch_boundaries_and_compatibility`; `model_version_and_dimension_mismatches_never_approve` | — |
| `REQ-TPL-005`/`ADR-0005` sem selfie | tipos só guardam `Template`; sentinelas em `debug_display_and_error_chains_never_leak_identity_or_vectors` (relatório inteiro, `set.templates()`), `template_and_session_debug_are_redacted`, `free_text_of_inference_failures_is_scrubbed_...` | Descarte sem zeroize; `Display` de `OpaqueSubjectId` (T10) imprime a identidade |
| `REQ-VER-002` localização por identidade | `a_and_b_are_isolated_and_cross_claims_never_match`; `swapped_valid_records_are_detected_by_label_check`; e2e `ac5_repository_service_reproduces_legacy_store_on_real_models` | Reetiquetagem consistente do adaptador não detectada |
| `REQ-VER-005` sem 1:N | trait sem listagem/busca; `absent_identity_has_no_fallback_and_runs_no_comparison` | — |
| `REQ-ENR-004` múltiplos templates | `batch_limits_multiple_templates_and_unsupported_verification` | Verificação de múltiplos templates não suportada (sem agregação) |
| `REQ-ENR-005/006` novo enrollment | `deleting_a_preserves_b_and_reenrollment_is_an_explicit_new_operation`; `duplicate_enrollment_is_refused_and_keeps_original` | A autorização de exclusão/recadastro é da aplicação; nenhum fluxo de autorização foi implementado |
| `REQ-LCY-001` identidade externa | `SubjectKey`/`invalid_ids_fail_before_any_inference` | Identidade gerada internamente não implementada |
| `REQ-LCY-002` exclusão rastreável | `DeletionReceipt`; `contract_delete`; `adapter_read_and_delete_errors_are_typed_and_do_not_lose_data` | Sem trilha de auditoria persistente |
| `REQ-LCY-004` offline/sincronização | fluxo offline completo em RAM | Sincronização não implementada |

Níveis de evidência: **teste de contrato** (`vultus-core/tests/template_storage.rs`) prova o comportamento exigido de qualquer adaptador. **Fluxo offline** (`vultus-infer/tests/template_storage.rs`, e2e T10) prova a integração com detector/qualidade/embedder sintéticos e, no e2e, modelos reais já em cache. **Garantias de produção** (durabilidade, criptografia, anti-rollback, zeroização, autorização) **não existem** nesta etapa.

## 8. Mutações e comandos reproduzíveis

Todos os comandos rodam offline na raiz do repositório.

```bash
cargo test -p vultus-core --offline --locked --test template_storage
cargo test -p vultus-core --offline --locked --doc storage
cargo test -p vultus-infer --features rt-tract --offline --locked --test template_storage
cargo test -p vultus-infer --features rt-tract --offline --locked --doc storage
CARGO_NET_OFFLINE=true cargo xtask e2e      # inclui as provas T10 e a ac5 do repositório, 0 ignorados
cargo xtask api --write && git diff crates/vultus-core/api/public-api.txt   # somente linhas '+'
cargo xtask ci
```

Mutações em cópia temporária (`rsync` do repositório para `/tmp`, nunca no original), alterando `crates/vultus-core/src/storage.rs`:

| Mutação | Teste que falha |
|---|---|
| remover a checagem de existência em `create_exclusive` (sobrescrita silenciosa) | core: `reference_repository_satisfies_contract`, `contract_works_through_trait_object`, `concurrent_creation_is_exclusive`. infer: `duplicate_enrollment_is_refused_and_keeps_original`, `concurrent_enrollment_of_one_identity_has_exactly_one_winner`, `debug_display_and_error_chains_never_leak_identity_or_vectors` |
| `read` com fallback para outro registro (ignora isolamento) | core: `reference_repository_satisfies_contract`, `contract_works_through_trait_object`. infer: `absent_identity_has_no_fallback_and_runs_no_comparison`, `deleting_a_preserves_b_and_reenrollment_is_an_explicit_new_operation`, `debug_display_and_error_chains_never_leak_identity_or_vectors` |
| `delete_all` que não remove | core: `reference_repository_satisfies_contract`. infer: `deleting_a_preserves_b_and_reenrollment_is_an_explicit_new_operation` |

Mutações de privacidade (cópia em `/tmp/t17mut`):

| Mutação | Teste que falha |
|---|---|
| `scrub_error` devolvendo o erro original (texto livre atravessa o serviço) | `free_text_of_inference_failures_is_scrubbed_on_enroll_and_verify_keeping_the_code` |
| `OpaqueSubjectId` com `Debug` derivado | `debug_display_and_error_chains_never_leak_identity_or_vectors` |
| `Template` e `SessionId` com `Debug` derivado | `debug_display_and_error_chains_never_leak_identity_or_vectors`, `template_and_session_debug_are_redacted` |

Reaplicado o arquivo íntegro, todos os testes passam.
