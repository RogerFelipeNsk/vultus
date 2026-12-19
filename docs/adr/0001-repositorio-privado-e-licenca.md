# 0001 — Repositório privado e licença proprietária até decisão jurídica

- **Status:** Aceito
- **Data:** 2026-12-15

## Contexto

Conforme `docs/plans/plan.md` (§14) e a revisão crítica em `docs/plans/plan-revised.md` (item 2), o modelo comercial pretendido para o Vultus envolve uso pessoal/educacional e incorporação empresarial gratuita com proibição de revenda de derivados (*source-available*), o que não é compatível com licenças aprovadas pela OSI.

Publicar código antes de definir os termos jurídicos definitivos torna o conteúdo efetivamente "todos os direitos reservados" de forma ambígua e impede retratar histórico já publicado em repositórios públicos.

## Decisão

1. Manter o repositório privado durante o desenvolvimento inicial até conclusão da revisão jurídica.
2. Adotar licença proprietária provisória no arquivo `LICENSE` na raiz (`Copyright (c) 2026 RogerFelipeNsk. All rights reserved.`, sem concessão de licença) e `LicenseRef-Proprietary` com `publish = false` em todos os pacotes do workspace Cargo.
3. Impedir automaticamente via gate `cargo xtask policy` e `cargo deny` a entrada de pacotes publicáveis, arquivos de licença divergentes ou dependências com licenças incompatíveis (como GPL/LGPL/AGPL/MPL).

## Alternativas consideradas

- **Abrir o repositório imediatamente com licença indefinida:** descartada pelo risco jurídico irretratável em commits públicos.
- **Adotar licença OSI permissiva (MIT/Apache-2.0) provisória:** descartada porque conflita com a restrição de revenda de derivados antes da definição jurídica.

## Consequências

- Segurança jurídica para evoluir o PoC sem expor propriedade intelectual nem assumir termos irreversíveis.
- Exige revisão jurídica dedicada antes de qualquer publicação externa ou mudança para modelo *source-available* (ex.: BUSL, Elastic License, PolyForm) ou *dual licensing*.
