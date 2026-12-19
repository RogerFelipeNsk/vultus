# 0007 — Padrões de referência, métricas de fairness e calibração empírica

- **Status:** Aceito
- **Decidido por:** RogerFelipeNsk, 2026-12-15 — Opção B, conforme recomendação.
- **Data:** 2026-12-15

## Contexto

Conforme `docs/plans/plan.md` (§11, §12, §16, §18) e a revisão em `docs/plans/plan-revised.md` (L1, L2), o documento inicial listava indicadores biométricos (`FAR`, `FRR`, `EER`) e de PAD (`APCER`, `BPCER`, `ACER`), mas não formalizava as normas técnicas de referência nem incluía métricas de falha de aquisição/cadastro (`FTA`, `FTE`) e desagregação demográfica (*fairness*).

Para um produto com uso no Brasil e eventual atuação em cenários financeiros, adotar vocabulário normativo reconhecido e medir disparidades demográficas é indispensável para sustentar limites de alegações honestos e calibrar thresholds com rigor.

## Opções consideradas

### Opção A — Usar métricas agregadas internas (`FAR/FRR/EER` e `APCER/BPCER/ACER`) sem referência normativa explícita nem recorte demográfico
- **Prós:** menor custo imediato de montagem de suíte e rotulagem de datasets no PoC/MVP.
- **Contras:** dificulta comparação técnica com auditorias externas e clientes regulados; oculta vieses de iluminação/tom de pele/faixa etária e falhas de aquisição (`FTA/FTE`) em populações reais brasileiras.

### Opção B — Adotar formalmente ISO/IEC 30107-3, 19795, 29794-5 e CEN/TS 18099 como vocabulário técnico de referência, incorporando `FTA/FTE` e recorte demográfico na avaliação
- **Prós:** estabelece definições padronizadas para qualidade facial (29794-5), testes biométricos (19795), PAD (30107-3) e ataques de injeção (CEN/TS 18099); expõe disparidades demográficas antes da versão 1.0; fundamenta alegações de eficácia exclusivamente em evidências medidas, sem prometer certificação formal sem auditoria acreditada.
- **Contras:** exige seleção cuidadosa de datasets com diversidade demográfica e licença comercial válida, além de maior esforço de análise na transição Alpha/Beta.

## Recomendação

Adotar a **Opção B**: referenciar explicitamente `ISO/IEC 30107-3`, `ISO/IEC 19795`, `ISO/IEC 29794-5` e `CEN/TS 18099` nos protocolos de teste e relatórios de avaliação; incluir `FTA` e `FTE` desde o Alpha e exigir desagregação demográfica de `FAR`, `FRR`, `FTA` e `FTE` para calibração final de thresholds antes da release 1.0, mantendo proibição estrita de declarar certificação sem avaliação acreditada.

## Consequências

- A suíte de avaliação (`bench/`) deverá padronizar os relatórios com metadados completos, protocolos alinhados às normas citadas e métricas por grupo demográfico.
- Thresholds definitivos ficam bloqueados até calibração empírica com datasets auditados e análise de risco.
- Documentação externa e interna permanece aderente ao princípio de honestidade técnica nas alegações.

## Requisitos afetados

- `REQ-QA-001`, `REQ-QA-002`, `REQ-QA-003`, `REQ-QA-004`, `REQ-QA-005`, `REQ-QA-009`, `REQ-QA-010`, `REQ-QA-011`
- `REQ-LIV-004`, `REQ-LIV-005`, `REQ-LIV-006`, `REQ-POL-004`, `REQ-LEG-005`
