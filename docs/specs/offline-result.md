# Contrato do resultado offline v1

Status: perfil fechado para o PoC host-only; proposta sujeita a revisão antes de produção.

## Perfil criptográfico

- Envelope: COSE_Sign1 conforme RFC 9052, com payload incorporado.
- Algoritmo único: COSE ES256 (`-7`), ECDSA P-256 + SHA-256 (RFC 9053); assinatura COSE de 64 bytes `r || s` em ordem big-endian.
- Chave pública: SEC1 uncompressed P-256, 65 bytes, instalada no trust registry fora do token.
- Sig_structure: `CBOR(["Signature1", protected_header_bstr, external_aad, payload_bstr])`; external AAD literal `vultus/offline-result/v1`.
- Cabeçalho protegido: mapa determinístico contendo somente `alg=-7` e `kid` (1–64 bytes). Sem cabeçalho desprotegido, tag COSE, parâmetro extra ou parâmetro crítico. `kid` seleciona registro pré-configurado; não estabelece confiança.
- Limites PoC: token <= 16 KiB, payload <= 4 KiB, identificadores textuais <= 128 bytes UTF-8 sem controles. Schema v1 é array de posição fixa; bytes CBOR devem ser determinísticos e iguais ao re-encode. Mapas duplicados são recusados pelo parser COSE; arrays exatos evitam chave de campo duplicada.

Não usar JSON, algoritmo anunciado pelo emissor, chave incluída no token, payload detached ou atualização silenciosa de schema. Versões, perfil e domain desconhecidos falham fechados.

## Payload CBOR exato

Array de 14 itens, nesta ordem (sem itens opcionais):

| Índice | Tipo/limite | Origem e regra |
|---:|---|---|
| 0 | uint `1` | versão do schema |
| 1 | texto literal `vultus/offline-result/v1` | domínio/protocolo |
| 2 | texto issuer, 1–128 bytes | deve corresponder à entrada confiável do `kid` |
| 3 | texto audience, 1–128 bytes | igual ao destinatário/challenge esperado |
| 4 | texto operation, 1–128 bytes | igual à operação esperada pelo relying party |
| 5 | bstr 16 bytes | `SessionId` opaco do `VerificationOutcome` |
| 6 | bstr 32 bytes | desafio aleatório gerado pelo verificador |
| 7 | uint Unix seconds | emissão do desafio no relógio do verificador |
| 8 | uint Unix seconds | expiração; PoC usa emissão + 120 s |
| 9 | texto enum fechado | decisão core: `approved`, `rejected:*`, `inconclusive:*` mapeada de `Decision` |
| 10 | texto enum fechado | `offline_unattested`, `offline_attested` ou `online`; PoC aceita somente `offline_unattested` |
| 11 | texto policy id | cópia de `VerificationOutcome::policy_id().id()` |
| 12 | texto policy version | cópia de `VerificationOutcome::policy_id().version()` |
| 13 | array vazio | allowlist de evidência neste perfil é vazia; sem scores/sinais brutos |

Não contém selfie, frame, template, embedding, ID pessoal, chave/segredo, score biométrico, peso, log ou caminho local. Alterar ordem/campo requer uma nova versão de domínio/schema.

`SessionId` v1 é limitado pelo PoC a 16 bytes opacos para manter tamanho/canonicalização explícitos. O core aceita outros comprimentos, portanto o protótipo recusa uma sessão não representável; uma extensão de tamanho deve ser versão futura.

## Relação com o core e autorização

O único caminho público de assinatura recebe `&VerificationOutcome`; o chamador não passa `decision` nem `assurance`. O PoC serializa `Decision`, `AssuranceLevel`, `PolicyId` e `SessionId` tipados. Se o core retornar `Inconclusive(RequireAdditionalStep)` + `OfflineUnattested`, esses mesmos valores continuam após verificação. A assinatura não os eleva, não substitui política e não prova captura íntegra.

O resultado do verificador expõe `signature_valid` e os valores assinados, mas fixa `authorized=false`. Um relying party produtivo deve executar política própria, avaliar frescor/revogação e aplicar nível de garantia mínimo. `offline_attested` requer validação de atestação independente; `online` requer autoridade online; não são selecionáveis pelo emissor confiável sem prova independente.

## Confiança, desafio, tempo e revogação

O relying party gera desafio aleatório de 32 bytes via CSPRNG, registra nonce/hash e contexto esperado (audience, operação, sessão, política/version), emissão/expiração e estado `Pending`. O PoC guarda o estado em `ChallengeStore`, um mutex em memória compartilhável entre instâncias `Verifier`. Depois de parse/canonicalização, perfil, assinatura, chave/emissor/revogação, assurance, hora e contexto válidos, consumo ocorre numa seção atômica; assinatura ou contexto inválidos deixam desafio disponível. O teste cria duas instâncias `Verifier` distintas com o mesmo `ChallengeStore`; numa corrida, exatamente uma consome.

O `now` recebido pelo verificador representa fonte temporal confiável e injetada pelo relying party; horário assinado pelo dispositivo nunca é fonte temporal. A cada chamada, antes de parsear o token ou consultar trust/revogação, o PoC registra esse `now` no watermark compartilhado e recusa valor menor que o último observado, mesmo se a chamada depois rejeitar por token malformado, expiração ou revogação vencida. Registrar tempo não consome challenge. Aceite temporal do token é `issued_at <= now < expires_at`. Assim, rejeitar em `expires_at` impede que uma chamada posterior com `expires_at - 1` retroceda a hora e aceite o mesmo token. Um restart perde desafios (fail closed); não restaura pending. Produção exige store transacional anti-rollback e relógio confiável. Sem esses recursos, sem challenge válido, com clock revertido/indisponível, estado perdido ou snapshot de revogação ausente/expirado, exigir online/nova etapa ou rejeitar operação sensível.

Rotação registra novo `kid`/chave por canal administrativo confiável, delimita validade, revoga chave comprometida e atualiza snapshots assinados com prazo. Snapshot expirado/desconhecido não significa chave válida. O PoC usa registry em memória, não um protocolo de distribuição.

## Compatibilidade móvel proposta, ainda não exercitada

P-256/ES256 está disponível em [Android Keystore](https://developer.android.com/privacy-and-security/keystore?authuser=63) conforme capacidade do aparelho e em [Apple Secure Enclave P-256](https://developer.apple.com/documentation/cryptokit/secureenclave/p256). Android pode oferecer hardware diferente ou fallback software. Secure Enclave cria chaves e não importa uma chave de host; Keychain armazena material segundo política própria. Não assumir mesmas garantias, importação, atestação ou requisito biométrico entre sistemas.

Em aparelho, gerar chave de assinatura no armazenamento protegido quando disponível; atestar/registrar por autoridade independente e associar apenas a operação ao `kid`. Fallback sem hardware deve receber assurance menor e política pode exigir rede/etapa adicional. Prompt biométrico do SO não equivale a reconhecimento facial e decisão do Vultus. Host, simulador e esta prova não declaram hardware binding ou atestação.

Chaves de assinatura, AEAD de template e sync são distintas. Template futuro usa envelope autenticado com versão, AES-256-GCM/nonce único de 96 bits/tag 128 bits e AAD vinculando versões de envelope/schema/modelo e identificador opaco. Migração valida e recriptografa com nonce novo; pesos precisam origem/digest/versionamento confiáveis. Nenhum desses mecanismos móveis está implementado aqui.

## Interoperabilidade

O vetor público em `crates/vultus-offline-poc/vectors/es256-v1.txt` contém apenas payload, chave pública, assinatura `r||s` e Sig_structure. `scripts/verify-vector.py` monta SPKI P-256 e transforma `r||s` em DER INTEGERs (incluindo padding de sinal); OpenSSL verifica SHA-256/ECDSA sobre os bytes Sig_structure armazenados. A conversão é somente codificação ASN.1, não operação criptográfica. O vetor é sintético e não contém chave privada.

Referências: [RFC 9052](https://www.rfc-editor.org/rfc/rfc9052.html), [RFC 9053](https://www.ietf.org/ietf-ftp/rfc/rfc9053.html), [RFC 8949](https://www.rfc-editor.org/rfc/rfc8949.html).
