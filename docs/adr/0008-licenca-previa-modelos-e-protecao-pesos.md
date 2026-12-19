# 0008 — Auditoria prévia de licenças de modelos/datasets e proteção de pesos

- **Status:** Aceito
- **Decidido por:** RogerFelipeNsk, 2026-12-15 — Opção B, conforme recomendação.
- **Data:** 2026-12-15

## Contexto

Conforme `docs/plans/plan.md` (§6, §7, §14, §16, §17) e a revisão em `docs/plans/plan-revised.md` (P1, L5, A2, A4), grande parte dos pesos pré-treinados populares de reconhecimento facial (como variantes da família InsightFace/ArcFace) foi treinada em datasets restritos a uso não comercial (ex.: MS1M, WebFace) ou possui licenciamento incompatível com incorporação empresarial gratuita.

Além disso, conforme a revisão (L5), modelos avançados ou proprietários distribuídos em pacote aberto podem ter seus pesos extraídos trivialmente caso não exista estratégia de proteção ou entrega separada antes de qualquer publicação do código-fonte.

## Opções consideradas

### Opção A — Selecionar modelos por acurácia/latência no PoC e auditar licenças e proteção de pesos apenas no Beta
- **Prós:** acelera prototipagem inicial no PoC.
- **Contras:** risco elevado de invalidar todos os benchmarks, calibrações e integrações quando modelos não comerciais forem reprovados na auditoria tardia; expõe pesos proprietários se o repositório for aberto sem estratégia definida.

### Opção B — Gate obrigatório de auditoria de licença de modelos/pesos/datasets no PoC (pré-benchmark) + estratégia formal de proteção/entrega separada de pesos avançados
- **Prós:** impede desperdício de esforço em modelos juridicamente inviáveis (especialmente para PAD e embeddings); cria inventário rastreável antes dos benchmarks; define separação clara entre modelos base licenciáveis e pesos avançados comerciais (entrega separada ou cifra em repouso/carregamento autenticado).
- **Contras:** restringe o conjunto inicial de modelos candidatos no PoC (exigindo pesquisa criteriosa de pesos com licença comercial limpa ou treinamento futuro).

## Recomendação

Adotar a **Opção B**: exigir que todo modelo, peso e dataset candidato seja auditado e registrado com classificação verde (ou exceção documentada) **antes** do benchmark no PoC; e definir, para modelos avançados do modelo comercial, entrega separada e proteção de pesos (cifra em repouso com verificação de integridade em tempo de carga) antes de qualquer abertura pública do código.

## Consequências

- A escolha do modelo piloto do PoC fica condicionada ao resultado da auditoria de licenças (conduzida em `models/registry.toml`).
- O modelo comercial (`plan.md` §14) ganha separação técnica explícita entre core/modelos base e módulos/modelos avançados entregues separadamente.
- Nenhum benchmark comparativo oficial do PoC deve utilizar modelos com licença desconhecida ou estritamente acadêmica sem registro de exceção controlada.

## Requisitos afetados

- `REQ-LEG-001`, `REQ-MOD-004`, `REQ-MOD-006`
