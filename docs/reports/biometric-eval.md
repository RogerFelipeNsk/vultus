# Relatório demonstrativo da avaliação biométrica

## Identificação

Este relatório reproduz a execução da fixture sintética `bench/eval/synthetic-v1.json` com `cargo xtask eval`, sem rede, captura ou inferência. A saída completa e versionada está em [`bench/eval/synthetic-report.json`](../../bench/eval/synthetic-report.json); metodologia e limites estão em [`docs/specs/biometric-eval.md`](../specs/biometric-eval.md).

Metadados declarados pela fixture: dataset `vultus-synthetic-eval` versão `1.0.0`; modelo sintético `synthetic-score-v1`; dispositivo `host-fixture`; condições: scores sintéticos escritos à mão, sem imagens; thresholds de verificação e PAD iguais a `0.5`. A fixture contém 9 tentativas, 3 pares genuínos, 2 impostores, 3 ataques em duas espécies e 4 apresentações bona fide.

## Resultado e cálculo independente

- FAR: 1/2 = 0,5. A igualdade conta como aceitação (`score >= 0.5`), incluindo o impostor com score `0.5`.
- FRR: 1/3 = 0,333333…. O genuíno com score `0.4` é rejeitado.
- EER estimada: 0,4. Na varredura, entre threshold `0.9` (FAR 0, FRR 2/3) e `0.5` (FAR 1/2, FRR 1/3), a diferença FAR−FRR passa de −2/3 para +1/6. A interpolação linear cruza em 4/5 do intervalo: FAR=FRR=0,4. Separação perfeita e empate total também são cobertos pelos testes unitários; o empate total produz 0,5.
- PAD: BPCER 1/4 = 0,25. `screen_replay`: APCER 1/2 = 0,5 e ACER (0,5+0,25)/2 = 0,375. `printed_photo`: APCER 0/1 = 0 e ACER (0+0,25)/2 = 0,125. Não há média que dilua espécies.
- Operacional: FTA 1/9; FTE 1/4. A tentativa com aquisição falha não pertence à população de cadastro; seu cadastro está `not_applicable`, impedindo dupla contagem. Grupo `cohort-a` tem FRR 1/2; `cohort-b`, FRR 0/1. O par impostor com sujeitos de `cohort-a` e `cohort-b` é atribuído uma vez a `unknown`; a população FTE de `unknown` tem denominador zero e valor indisponível.

## Execução observada

Comando positivo executado:

```text
cargo xtask eval --input bench/eval/synthetic-v1.json --output bench/eval/synthetic-report.json
relatório agregado escrito; tentativas avaliadas: 9
```

Prova negativa executada com threshold PAD `1.5` em cópia temporária da entrada:

```text
exit=1
erro: limiar não finito ou fora de [0,1]
report_exists=False
```

A saída negativa foi código não zero e não deixou relatório. Os testes de integração invocam a CLI real para JSON malformado, campo/tipo inválido, IDs duplicados, combinações incompatíveis, scores/thresholds inválidos e colisão entre entrada e saída; verificam também que o parser não ecoa marcador de conteúdo sensível.

## Escopo e limitações

Os resultados acima validam somente contrato e aritmética da ferramenta. Não representam desempenho real, equidade, resistência a fraude ou validação em campo; não são certificação nem declaração de conformidade. O alinhamento metodológico limitado à [ISO/IEC 19795-1:2021](https://www.iso.org/standard/73515.html) e à [ISO/IEC 30107-3:2023](https://committee.iso.org/standard/79520.html), e os limites relativos à [ISO/IEC 29794-5:2025](https://www.iso.org/standard/81005.html), à [CEN/TS 18099:2024](https://app.nbn.be/data/r/platform/frontend/detail?lang=en&p40_id=2668052&p40_language_code=en) e à [ISO/IEC 19795-10:2024](https://committee.iso.org/standard/81223.html), estão descritos na especificação. A saída por grupos não satisfaz os requisitos de avaliação demográfica da ISO/IEC 19795-10:2024. Calibração e teste final devem ser separados e requerem dados licenciados, representativos e protocolo próprio.
