# 0005 — Versionamento de templates por modelo, política de selfie original (D2) e proteção contra account takeover

- **Status:** Aceito
- **Decidido por:** RogerFelipeNsk, 2026-12-15 — Opção B; selfie original descartada após extração (D2).
- **Data:** 2026-12-15

## Contexto

Conforme `docs/plans/plan.md` (§5, §9, §11, §16) e a revisão em `docs/plans/plan-revised.md` (P4, A1, A4), embeddings faciais extraídos por modelos distintos (ou versões distintas do mesmo modelo) não são compatíveis no mesmo espaço vetorial. A substituição de um modelo invalida comparações diretas contra templates legados.

Esse fato cria duas decisões acopladas que impactam o formato de template, sincronização e LGPD: (1) se a selfie original do enrollment deve ser descartada após extração ou retida cifrada para permitir reextração futura (decisão pendente D2 do usuário); e (2) como proteger fluxos de atualização e novo enrollment para que não se tornem vetor de account takeover.

## Opções consideradas

### Opção A — Templates sem vínculo de modelo ou armazenamento permanente da selfie original por padrão
- **Prós:** permite reextrair embeddings silenciosamente ao trocar de modelo sem pedir novo enrollment ao usuário.
- **Contras:** sem versionamento, comparações entre modelos distintos produzem FAR/FRR inválidos; manter a selfie original em repouso amplia drasticamente o impacto em vazamentos e conflita com minimização de dados e LGPD caso não haja justificativa estrita.

### Opção B — Template versionado por identificador/versão do modelo + descarte imediato da selfie original por padrão (re-enrollment assistido na migração) + verificação obrigatória no novo enrollment
- **Prós:** impede comparação inválida entre embeddings de modelos diferentes; maximiza minimização de dados e aderência à LGPD ao não armazenar fotos originais; protege atualização facial contra account takeover exigindo verificação contra o template atual ou autenticação externa forte.
- **Contras:** na troca de modelo de embedding, usuários precisam passar por novo enrollment ou período de convivência dual-model até migração; exige definição de protocolo de múltiplas capturas no enrollment.

### Opção C — Template versionado por modelo + retenção opcional cifrada da selfie apenas mediante política explícita do controlador (D2 configurável)
- **Prós:** preserva versionamento estrito e descarte por padrão (seguro em privacidade), mas permite ao integrador com base legal específica habilitar cofre cifrado separado para reextração sem quebrar o core.
- **Contras:** aumenta complexidade do armazenamento, gestão de chaves e documentação jurídica/RIPD caso o modo opcional seja ativado; depende de decisão explícita de produto/jurídico (D2).

## Recomendação

Adotar a **Opção B como padrão seguro** (templates obrigatoriamente versionados por `model_id` e `model_version`, descarte imediato da selfie original após extração e validação de qualidade, e novo enrollment condicionado à verificação contra template válido ou prova externa de autenticação), mantendo a **decisão D2** explícita para avaliação final do usuário antes do MVP sobre suportar ou não modo opcional de retenção cifrada da selfie em cofre separado (Opção C).

## Consequências

- O formato binário/serializado de template definido no desenho criptográfico deverá carregar `model_id`, `model_version` e metadados de criptografia autenticada.
- A API de comparação deve recusar ou sinalizar incompatibilidade quando o modelo ativo diferir da versão registrada no template armazenado.
- Fluxos de atualização facial passam a exigir pré-condição de autorização explícita, mitigando substituição fraudulenta de identidade.

## Requisitos afetados

- `REQ-ENR-003`, `REQ-ENR-005`, `REQ-ENR-006`
- `REQ-TPL-002`, `REQ-TPL-003`, `REQ-TPL-004`, `REQ-TPL-005`
- `REQ-LCY-004`, `REQ-SEC-003`
