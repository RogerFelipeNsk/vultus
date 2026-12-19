# Relatório do PoC de resultado offline

Status: evidência host-only para a tarefa T12. Não é teste móvel, auditoria ou aprovação de produção.

## Como executar

Pré-requisito: Rust toolchain do workspace (Rust 1.100) e OpenSSL 3+ apenas para a verificação independente. Faça preparo online uma vez para buscar as dependências permitidas e compilá-las; depois, os comandos do PoC executam offline:

```sh
cargo fetch
cargo test --offline -p vultus-offline-poc
cargo run --offline -p vultus-offline-poc -- demo
python3 crates/vultus-offline-poc/scripts/verify-vector.py
```

O `demo` usa sinais sintéticos sem PAD/liveness e sem risco de dispositivo. `vultus-core` produz `Inconclusive(RequireAdditionalStep)` + `offline_unattested`; uma chave P-256 é gerada em memória, a chave pública é instalada no trust registry do processo antes de verificar e o desafio de 32 bytes é criado pelo verificador. Saída esperada:

```text
signature_valid=true
decision=inconclusive:require_additional_step
assurance=offline_unattested
authorized=false
challenge_ttl_seconds=120
private_key_persisted=false
```

O código não imprime token, chave privada ou material de template. Na demonstração, o trust registry é de teste no mesmo processo e não representa provisionamento independente de produção.

## Provas automatizadas

`cargo test -p vultus-offline-poc` cobre resultado T10 restrito, adulteração/truncamento/tamanho excessivo, chave desconhecida/errada/revogada, assinatura inválida, tempo expirado/futuro, assurance `offline_attested` assinada, audience/operação/sessão divergentes, challenge não consumido por falhas, replay e rollback de relógio. Testes de regressão usam cada mesmo store: rejeitar em `expires_at` e depois tentar `expires_at - 1` retorna rollback; rejeitar por revogação vencida e depois fornecer um `now` anterior também retorna rollback, mantendo o challenge pendente. Testes de limite positivo usam stores separados. O teste de corrida usa duas instâncias `Verifier` distintas compartilhando um `ChallengeStore`; uma única chamada consome o challenge. As entradas são sintéticas; nenhum fixture biométrico é usado.

OpenSSL verifica o vetor estático positivo independentemente de `ring` e `coset`, usando os bytes exatos de Sig_structure como entrada de SHA-256. A assinatura COSE é `r||s`; o script converte para DER `SEQUENCE(INTEGER r, INTEGER s)` com padding positivo conforme ASN.1, monta SubjectPublicKeyInfo P-256 a partir da chave pública SEC1 e executa `openssl dgst -sha256 -verify`. O script não cria, recebe ou persiste chave privada.

## Evidências executadas nesta entrega

- `CARGO_TARGET_DIR=/tmp/vultus-t12-target cargo test --offline -p vultus-offline-poc` — `cargo test: 10 passed (3 suites, 0.00s)`. Target separado da prova em cópia temporária.
- `CARGO_TARGET_DIR=/tmp/vultus-t12-target cargo run --offline -p vultus-offline-poc -- demo` — saída acima: assinatura válida, decisão inconclusiva, `offline_unattested`, `authorized=false`, sem persistir chave.
- `python3 crates/vultus-offline-poc/scripts/verify-vector.py` — `Verified OK`; `sig_structure=independently_reconstructed_and_exact`; conversão somente `COSE_raw_rs_to_DER_only`.
- `CARGO_TARGET_DIR=/tmp/vultus-t12-target cargo clippy --offline -p vultus-offline-poc --all-targets -- -D warnings` — `cargo clippy: No issues found`.
- `cargo deny check --hide-inclusion-graph` — `advisories ok, bans ok, licenses ok, sources ok`. O checker informa avisos de versões duplicadas em dependências do grafo do workspace; não falha nem altera allowlists/gates.
- Provas de mutação em duas cópias descartáveis do workspace, cada uma com `CARGO_TARGET_DIR` exclusivo, executando `cargo test --offline -p vultus-offline-poc`: removendo somente a chamada de verificação de assinatura, a suíte falhou em `invalid_signature_does_not_consume_challenge` e `tampering_truncation_oversize_unknown_key_and_bad_signature_reject` (8 passaram, 2 falharam); removendo somente `pending.remove` e `consumed.insert`, falhou em `expiry_future_wrong_context_replay_and_revocation_fail_closed` e `concurrent_verification_consumes_challenge_once` (8 passaram, 2 falharam). O original recompilado em target isolado manteve 10/10 testes verdes; a prova concorrente instancia dois `Verifier` que compartilham o mesmo store.
- `cargo xtask docs` — exit 0; `git diff --check` — exit 0; ambos executados antes da revisão final deste relatório.
- O gate completo `cargo xtask ci` será executado por último após esta edição do relatório; o resultado será registrado na SUBMISSION.

## Limitações

- A chave de demonstração e o estado de challenge são efêmeros em memória. Restart perde challenges e não há persistência anti-rollback, sincronização ou revocation snapshot distribuído.
- O PoC não implementa Android Keystore, Keychain, Secure Enclave, atestação, hardware-bound operation, captura/PAD, templates AEAD, proteção de modelo, autorização de operação ou backend.
- Um relógio injetado e um watermark no processo detectam rollback observado durante a execução; não estabelecem tempo confiável em dispositivo controlado por atacante.
- A assinatura prova origem dos bytes para uma chave no registry. Não prova que captura/sinais são verdadeiros, nem aumenta assurance ou converte inconclusivo em aprovação.
- `coset` 0.4.2 tem API declarada em evolução. Versão fixada e testes de perfil reduzem variação, mas revisão independente/atualização de advisories é necessária antes de qualquer uso produtivo.

## Dependências

O crate `vultus-offline-poc` fixa `coset = 0.4.2` (estrutura COSE, Apache-2.0) e `ring = 0.17.14` (ES256/RNG, Apache-2.0/ISC). O restante do grafo vem do crates.io, sujeito às verificações `cargo deny` de license/advisory/sources já existentes; nenhum gate ou allowlist foi modificado.
