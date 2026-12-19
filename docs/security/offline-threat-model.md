# Modelo de ameaças: resultado offline

Status: desenho para PoC host-only; não é avaliação de produção nem certificação.

## Objetivo e propriedades distintas

O PoC autentica bytes de um resultado produzido pelo `vultus-core` e impede que um desafio em memória seja consumido duas vezes no mesmo processo. Quatro propriedades continuam independentes:

1. **Autenticidade dos bytes:** ES256 confirma que a chave privada correspondente assinou a Sig_structure exata.
2. **Confiança no emissor:** o verificador associa `kid` a uma chave, emissor, período e status de revogação obtidos fora do token.
3. **Integridade da captura:** a assinatura host-only não prova origem da câmera, ausência de hooking, nem vínculo frame→modelo→core.
4. **Autorização:** política do relying party decide separadamente. O PoC sempre retorna `authorized=false`; assinatura válida não autoriza a operação.

`offline_unattested` é de baixa garantia contra root, jailbreak, hooking e controle do processo. Um atacante que controla o dispositivo pode alterar chamadas ou falsificar sinais antes que o core produza o resultado. A assinatura protege o resultado depois de assinado; não corrige esse limite. A decisão T10 observada permanece `Inconclusive(RequireAdditionalStep)` porque faltavam sinais de PAD/liveness e risco do dispositivo.

## Ativos, atores, fronteiras e fluxo

**Ativos:** frames e estado de captura; template cifrado; pesos/digest e versão do modelo; chaves de resultado; trust registry e snapshot de revogação; sessão, desafio e estado de consumo; decisão, nível de assurance e versão de política; logs e backups.

**Atores:** usuário/dispositivo; aplicação e runtime Vultus; relying party/verificador; operador que provisiona chaves; distribuidor/atualizador do modelo; atacante local ou de rede; autoridade que publica status de chaves. O dispositivo não é autoridade para escolher sua própria chave confiável.

**Fronteiras:** câmera→runtime (dispositivo controlável); core→emissor (API tipada, mas mesmo processo); emissor→transporte/armazenamento (bytes hostis); token→verificador (parser hostil); trust/revogação→verificador (canal separado); template local↔sync (chaves de finalidade separada); verificador→operação protegida (política local).

Fluxo: captura → qualidade/similaridade/PAD/risco → `VerificationOutcome` do core → desafio criado pelo relying party → serialização versionada e assinatura → transporte/armazenamento não confiável → parsing estrito → trust/contexto/tempo → validação da assinatura → consumo atômico do desafio → decisão de autorização independente. O PoC não valida câmera, modelo, atestação ou operação protegida em aparelho.

## Ameaças e comportamento

| Ameaça / pré-condição | Impacto | Controle e teste | Falha e risco residual |
|---|---|---|---|
| Adulteração do payload, cabeçalho, assinatura ou truncamento | decisão/contexto alterados | Sig_structure cobre cabeçalho protegido + payload; parser exige COSE/CBOR canônico, perfil fechado e tamanho limitado; testes de alteração/truncamento | rejeitar sem consumir desafio. Implementação de criptografia/COSE ainda requer revisão independente antes de produção |
| Replay ou concorrência usando o mesmo token/desafio | operação repetida | challenge aleatório de 32 bytes, expiração, estado Pending→Consumed sob mutex; teste com duas threads e replay | somente uma chamada vence em processo único. Reinício/rollback de memória pode restaurar estado em produção |
| Substituição, chave desconhecida, rotação ou revogação offline | emissor falso ou chave antiga aceita | `kid` só seleciona chave do trust registry pré-configurado; validade, emissor e revogação verificados; teste de chave desconhecida/revogada | rejeitar status inválido/desconhecido; snapshot expirado precisa atualização online. O PoC não distribui trust nem snapshot |
| Substituição de modelo/pesos | comparação manipulada | origem assinada, versão e digest devem ser verificados por update pipeline; ADR-0008 e registro de modelo | exigir modelo confiável ou etapa online. PoC não carrega modelo nem prova sua origem |
| Root/jailbreak, debugger, hooking ou runtime comprometido | falsificação de sinais/resultado antes da assinatura | classificar como `offline_unattested`; não elevar assurance; teste de decisão T10 e token `offline_attested` indevido | garantia offline baixa; exigir outra etapa/online para operação sensível. A assinatura não atesta a execução |
| Captura injetada, câmera virtual ou frame reapresentado | comparação facial baseada em frame controlado | requer captura nativa/PAD e ligação verificável ao desafio em trabalho de plataforma; teste de ameaça e requisito de etapa | falha fechada por política ou exigir etapa adicional; não exercitado por este protótipo |
| Perda/roubo do dispositivo | exposição/uso de segredo ou template | chave de signing separada de AEAD/sync; revogar `kid`; template protegido com AEAD e acesso de plataforma | revogar e re-enrolar por fluxo autenticado; dados em dispositivo desbloqueado continuam expostos |
| Relógio alterado ou revertido | token expirado aceito / token futuro aceito | verificador injeta relógio; `issued_at <= now < expires_at`; watermark compartilhado registra cada tempo confiável observado inclusive em rejeição temporal/revogação vencida; testes de ordem, limites e rollback | hora local sozinha não é confiável. Após restart, sem relógio/estado confiável, conexão ou nova etapa |
| Rollback/restart de estado do desafio | desafio consumido reaparece | em memória é fail closed após restart (desafios perdidos); teste de nonce consumido. Produção necessita armazenamento transacional anti-rollback | proteção de uma execução não é proteção de dispositivo/reinicialização |
| Revogação indisponível ou antiga sem rede | chave comprometida segue aparentemente válida | registry local provisionado com validade; idade desconhecida/expirada não autoriza ação sensível | rejeitar ou consultar autoridade online. Sem conexão, risco de revogação não pode ser eliminado |
| Exposição de template, embedding, selfie, segredo ou log | vazamento biométrico e irreversível | payload contém nenhum deles; envelope de template AEAD; logs só status/códigos, nunca material criptográfico ou dado biométrico | comprometimento da chave/OS pode expor plaintext em uso; minimização e retenção curta |

## Chaves e dados relacionados

- **Resultado:** chave assimétrica P-256 gerada pelo provedor de plataforma em produção. `kid` vem de registro externo. Rotação cria novo `kid`, período de sobreposição definido por política, revoga a chave antiga e atualiza os verificadores. Perda de chave não permite recuperação da chave privada; registrar outra após autenticação forte. O host PoC gera chave efêmera apenas na memória.
- **Template:** chave AES-256-GCM por finalidade/escopo, separada da chave de assinatura. Nonce de 96 bits único sob a mesma chave; tag de 128 bits. AAD vincula versão de envelope, versão de schema/modelo e identificador opaco de registro. Migração valida envelope antigo, recriptografa com nonce novo e só então substitui; falha de autenticação interrompe migração. Perda de chave requer recuperação autorizada ou novo enrolamento.
- **Sincronização:** credenciais de transporte/chaves de sync independentes; TLS autenticado transporta envelope cifrado e não exporta chaves locais. Proteger origem e digest dos pesos com release assinado e política de versão/rollback.
- **Android:** Keystore pode manter material não exportável; TEE/StrongBox e atestação variam por aparelho. Validar cadeia, desafio, application identity, estado e política no servidor/autoridade independente. Fallback software recebe assurance inferior.
- **Apple:** Secure Enclave gera P-256 e não importa chave existente; Keychain pode armazenar representação protegida conforme a API. Não inferir equivalência entre Secure Enclave, Keychain e software. Simulator/host não prova hardware.
- Prompt biométrico do Android/iOS atesta autenticação do sistema sob sua política; não é a decisão facial 1:1 do Vultus. A chave vinculada ao hardware pode provar uma operação de chave, não origem de frame ou ausência de hook. Qualquer atestação e vínculo OFF-002 são opcionais e precisam validação independente.

## Referências primárias

- [RFC 9052 — estruturas e processamento COSE](https://www.rfc-editor.org/rfc/rfc9052.html), [RFC 9053 — algoritmos COSE](https://www.rfc-editor.org/rfc/rfc9053.html), [RFC 8949 — CBOR e codificação determinística](https://www.rfc-editor.org/rfc/rfc8949.html).
- [Android Keystore](https://developer.android.com/privacy-and-security/keystore?authuser=63) e [atestado de chave Android](https://developer.android.com/identity/digital-credentials/credential-issuer/keystore-attestation).
- [Secure Enclave P-256](https://developer.apple.com/documentation/cryptokit/secureenclave/p256), [proteção de chaves com Secure Enclave](https://developer.apple.com/documentation/security/protecting-keys-with-the-secure-enclave) e [CryptoKit no Keychain](https://developer.apple.com/documentation/cryptokit/storing-cryptokit-keys-in-the-keychain?changes=_8_5).
- Decisões do repositório: [ADR-0003](../adr/0003-niveis-assurance-resultado-offline.md), [ADR-0004](../adr/0004-telemetria-zero-por-padrao-opt-in.md), [ADR-0005](../adr/0005-template-versionado-selfie-e-novo-enrollment.md), [ADR-0008](../adr/0008-licenca-previa-modelos-e-protecao-pesos.md), [formato atual de template](../specs/template-format.md), [resultado T10](../reports/quality-verification-poc.md).

## Limites

Esta matriz não é auditoria de produção, avaliação de criptografia móvel, atestação, teste físico de câmera/PAD, análise de modelo nem validação legal. Não houve exploração de sistema real nem uso de credencial/dado real. Trust, revogação, armazenamento anti-rollback, vínculo hardware, captura e autorização produtiva permanecem trabalho futuro.
