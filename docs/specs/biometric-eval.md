# Avaliação biométrica offline

## Escopo e uso

`cargo xtask eval --input <entrada.json> --output <relatorio.json>` calcula métricas agregadas sobre registros já rotulados. A entrada é JSON UTF-8 com `schema_version: 1`; a fixture sintética versionada está em `bench/eval/synthetic-v1.json`. A ferramenta não captura imagens, acessa rede, executa modelos, estima atributos nem escolhe thresholds do SDK. Scores e thresholds são valores normalizados em `[0,1]`.

Cada `attempt_id` identifica um registro único e obrigatório. Os metadados obrigatórios são dataset e sua versão, versão do modelo, dispositivo, condições e configuração. Uma tentativa pode ter aquisição (`succeeded`/`failed`), cadastro (`succeeded`/`failed`/`not_applicable`), comparação genuína ou impostora e/ou apresentação bona fide ou ataque. Registro rejeitado não é impresso no log: erros de parsing e validação são resumidos sem incluir conteúdo da entrada. O relatório é escrito apenas após a validação de todo o arquivo e por substituição atômica. Entrada e saída precisam ser arquivos diferentes.

## Verificação 1:1

A decisão operacional é **aceitar se `score >= verification threshold`**, inclusive na igualdade.

- `FAR = pares impostores aceitos / pares impostores avaliados`.
- `FRR = pares genuínos rejeitados / pares genuínos avaliados`.

Numeradores e denominadores são reportados em unidades de pares. Falhas de aquisição não são pares e não entram nesses denominadores; são contabilizadas em FTA. Denominador zero produz `value: null` (indisponível), nunca uma taxa zero.

`EER` é uma estimativa empírica por varredura: os scores distintos são percorridos como thresholds, com todas as observações empatadas mudando juntas. São incluídos os extremos de rejeitar tudo e aceitar tudo. Se FAR e FRR cruzarem entre pontos adjacentes, a taxa é interpolada linearmente entre os dois pontos; se não cruzarem, reporta-se o ponto com menor diferença absoluta entre FAR e FRR, com desempate pela menor FAR. Se faltar qualquer classe, a estimativa é indisponível. Assim, os pares de scores genuínos `[0.5, 0.4, 0.9]` e impostores `[0.5, 0.2]` têm EER interpolada `0.4`; com todos os scores iguais, o extremo-varredura resulta em `0.5`.

## Avaliação PAD

A decisão é classificar como bona fide quando `score >= pad threshold`. Para cada espécie de ataque:

- `APCER = apresentações daquela espécie classificadas como bona fide / apresentações daquela espécie`.
- `BPCER = apresentações bona fide classificadas como ataque / apresentações bona fide avaliadas`.
- `ACER_especie = (APCER_especie + BPCER) / 2`.

O BPCER é a mesma referência bona fide para cada espécie; ACER é reportada separadamente por espécie. Não se calcula média global de espécies, pois seus tamanhos e taxas de erro podem diferir. Apresentações sem espécie ou bona fide com espécie são inválidas.

## Falhas operacionais e grupos

- `FTA = tentativas com aquisição falha / tentativas de aquisição`, em tentativas.
- `FTE = tentativas de cadastro falhas / tentativas de cadastro aplicáveis`, em tentativas. `not_applicable` não entra na população FTE; tentativa com aquisição falha precisa marcar cadastro `not_applicable` e fica apenas na população FTA, evitando contar a mesma falha como falha de aquisição e de cadastro.

Cada registro conta uma vez em cada população operacional aplicável. A ferramenta reporta totais e grupos para FAR, FRR, FTA e FTE; campo ausente de grupo vira `unknown`. Para métricas de comparação, o dataset fornece `subject_groups` com os rótulos dos dois sujeitos. A pessoa responsável por preparar/rotular o dataset fornece esses rótulos; o avaliador não os infere. Só se atribui o par ao grupo quando ambos os rótulos estão presentes e são iguais. Par entre grupos diferentes ou com qualquer rótulo ausente pertence uma única vez a `unknown`. O grupo da tentativa não substitui os rótulos dos dois sujeitos na comparação, e nenhuma linha de par é duplicada entre grupos. Para FTA/FTE, usa-se o grupo fornecido para a tentativa.

## Entrada inválida e privacidade dos resultados

O avaliador rejeita versão/tipo/campo desconhecido ou ausente, ID de tentativa vazio/duplicado, cadastro aplicável sem aquisição bem-sucedida, comparação sem aquisição bem-sucedida ou associada a cadastro falho, classe incompatível com metadados PAD, scores/thresholds não finitos ou fora de `[0,1]`, texto obrigatório vazio e saída que aponte para a entrada. JSON inválido (incluindo número não representável como finito) também falha. Nenhuma saída nova ou parcial é deixada em falha de parsing/validação. Os relatórios não incluem IDs nem registros individuais; quem prepara datasets deve evitar inserir dados pessoais nos metadados.

## Alinhamento, separação e limites

A metodologia usa o vocabulário e as métricas de teste biométrico FAR/FRR/EER da [ISO/IEC 19795-1:2021](https://www.iso.org/standard/73515.html) e o vocabulário de teste e reporte PAD APCER/BPCER/ACER da [ISO/IEC 30107-3:2023](https://committee.iso.org/standard/79520.html). A [ISO/IEC 29794-5:2025](https://www.iso.org/standard/81005.html) é referência para qualidade de imagem facial, e a [CEN/TS 18099:2024](https://app.nbn.be/data/r/platform/frontend/detail?lang=en&p40_id=2668052&p40_language_code=en) para detecção de ataques de injeção; esta ferramenta não calcula qualidade de imagem nem avalia IAD. A [ISO/IEC 19795-10:2024](https://committee.iso.org/standard/81223.html) trata variação demográfica, mas esta saída de grupos genéricos não atende a seus requisitos: os rótulos são fornecidos, a fixture não é representativa e não há estimativa de incerteza. Sem o texto integral/licenciado das normas e sem protocolo acreditado, não se afirma conformidade formal nem certificação. Este cálculo não cobre desenho amostral completo, intervalos de confiança, dependência entre capturas da mesma pessoa, agregação de sessão, nem taxonomia operacional completa de ataques.

Thresholds usados aqui são parâmetros explícitos do dataset para avaliação e não alteram nem calibram os thresholds do produto. Calibração e avaliação final devem usar partições independentes. Qualquer avaliação futura de produto requer dados licenciados, representativos e adequados ao uso previsto, protocolo pré-especificado, análise de incerteza e revisão apropriada. A fixture sintética demonstra aritmética e contrato do relatório; ela não estabelece desempenho real, equidade, resistência a ataques nem validação de campo. Nenhum resultado desta ferramenta isoladamente sustenta certificação ou alegação de justiça/performance de produção.

## Rastreabilidade e provas

| Requisito | Implementação/evidência | Limite que permanece |
|---|---|---|
| REQ-QA-001, REQ-QA-009 | FAR/FRR, EER e testes com igualdade, separação, empate, cruzamento e classe ausente em `xtask/src/eval.rs` e `xtask/tests/biometric_eval.rs` | alinhamento metodológico; sem conformidade formal, amostragem ou intervalos de confiança |
| REQ-QA-002, REQ-QA-010 | APCER por espécie, BPCER e ACER correspondente; fixture com dois tamanhos e erro em uma espécie | não demonstra eficácia PAD real nem cobre toda taxonomia de PAI |
| REQ-QA-003 | FTA/FTE sobre tentativas explicitamente elegíveis, geral e por grupo | fixture sintética não representa captura controlada nem uso em campo |
| REQ-QA-004 | FAR/FRR/FTA/FTE agregadas por rótulo fornecido, incluindo `unknown` | rótulos da fixture são sintéticos; sem alegação de equidade ou representatividade brasileira |
| ADR-0007, ISO/IEC 29794-5 e CEN/TS 18099 | limites e escopo declarados nesta especificação | avaliação de qualidade e injeção ficam fora desta CLI e exigem protocolos/dados próprios |
