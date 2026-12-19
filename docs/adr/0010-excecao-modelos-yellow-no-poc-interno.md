# 0010 — Exceção: modelos `yellow` permitidos apenas no PoC interno

- **Status:** Aceito
- **Decidido por:** RogerFelipeNsk, 2026-12-15
- **Data:** 2026-12-15

## Contexto

A auditoria da T03 ([LICENSE-AUDIT.md](../models/LICENSE-AUDIT.md), [registry.toml](../../models/registry.toml))
encontrou apenas dois modelos `green`, ambos de detecção (`blazeface-short-range`, `blazeface-full-range`).
Para reconhecimento, qualidade, PAD e landmarks/pose não há candidato público com código, pesos **e** dados de
treino comprovadamente compatíveis com uso comercial.

O [ADR-0008](0008-licenca-previa-modelos-e-protecao-pesos.md) e o `REQ-LEG-001` exigem que modelos usados em
benchmark sejam `green` **ou** estejam cobertos por exceção documentada em ADR. Sem exceção, o PoC não consegue
demonstrar verificação 1:1, que é o critério de saída da fase (`plan.md` §15).

## Decisão

1. Modelos classificados como `yellow` (código e pesos com licença permissiva; dúvida apenas sobre dados de treino)
   podem ser usados **somente** em PoC e benchmarks internos: não são distribuídos em pacote, app de terceiros,
   release, repositório público ou demonstração externa.
2. Modelos `red` e `unknown` continuam proibidos, inclusive no PoC.
3. Pesos de modelos `yellow` não são versionados no repositório; são baixados por script com verificação de
   digest para um diretório ignorado pelo Git.
4. O gate `models` (a implementar) deve: aceitar `yellow` apenas com marcação explícita de uso `internal-poc`;
   reprovar qualquer artefato de release/empacotamento que inclua modelo que não seja `green`.
5. Antes do MVP, cada capacidade sem `green` precisa de um caminho definido em novo ADR: parecer jurídico favorável,
   licença comercial ou modelo treinado com dados próprios/consentidos.

## Alternativas consideradas

- **PoC só com `green`:** BlazeFace + heurísticas; descartada porque o PoC não demonstraria verificação 1:1.
- **Licenciar modelo comercial agora:** descartada para o PoC por prazo e custo; permanece como opção para o MVP.
- **Treino próprio agora:** caminho mais longo; permanece como opção para o MVP.

## Consequências

- O PoC pode medir pipeline completo, latência e memória com modelos realistas.
- Resultados de qualidade biométrica obtidos com modelos `yellow` são indicativos e não valem como evidência de
  produto; devem ser refeitos com os modelos definitivos.
- Dívida explícita: substituição ou regularização de todos os modelos `yellow` antes do MVP.
