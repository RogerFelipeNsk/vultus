# Relatório preliminar de saída do PoC

**Data de consolidação:** 2026-12-18

**Veredito:** **PENDENTE** — falta a validação em aparelho Android físico da T09b.

**Escopo:** consolidar evidências da Fase 1 disponíveis no checkout; não declarar fase concluída, SDK pronto para produção, conformidade normativa, desempenho móvel ou aprovação biométrica.

## 1. Veredito e critério de saída

O plano original define a saída da Fase 1 como (1) fluxo demonstrável em dispositivo real, (2) medições reproduzíveis e (3) decisões sobre runtime e modelos documentadas (plano §15, registro local de orquestração). Os três itens são tratados separadamente abaixo. O primeiro está **pendente**; medições host são reproduzíveis, mas medições móveis combinadas e repetíveis ainda faltam; decisões estão documentadas, embora sejam provisórias e dependam de modelos com licença e de validação física. Portanto, a saída do PoC permanece **PENDENTE**.

Na reconciliação das fontes, a expressão do STATUS “T09b emulador validado” é lida como validação da etapa de emulador: o [relatório T09a](camerax-android.md) marca explicitamente os resultados físicos pendentes e descreve a execução no AVD, enquanto o plano §15 exige dispositivo real. Para T11b, o estado de assinatura bloqueia uma demo iOS física, mas não altera o critério de saída Android do plano. As mensagens finais de aprovação das tarefas T01–T13 confirmam o limite por etapa; em especial, T10 (registro local de orquestração) foi aprovada como host-only e T13 como ferramenta sintética, não evidência de campo.

“Aprovado” em uma tarefa significa que a entrega daquela tarefa passou por revisão, não que o critério físico da Fase 1 foi cumprido. A T09b foi validada no emulador, mas aguarda aparelho físico. A T11b está escalada/suspensa por assinatura Apple e não é critério adicional de saída: o plano §15 pede prova Android em dispositivo real e o spike iOS da T11 já tem evidência no simulador.

## 2. Entregas da Fase 1 e critérios de saída

| Entrega do plano §15 | Evidência relativa verificável | Estado e limite | Ação restante |
|---|---|---|---|
| Core Rust compilável e testável | T01/T04; API versionada, política, contratos e gates em registro local de orquestração | Implementado e aprovado para o escopo do PoC. Provas automatizadas em host não são prova de comportamento em dispositivo. | Continuar gates e revisão de contratos antes de cada release. |
| Integração inicial com Android | [Relatório Android FFI/AAR](ffi-android.md): AAR release com ABI `arm64-v8a` e `armeabi-v7a`, inspeção ELF e consumidor mínimo; registro local de orquestração | Build e integração consumidora validados no host. Compilação cruzada não equivale a instalação ou execução física. | Executar T09b em aparelho e medir o pipeline pertinente. |
| Captura nativa em dispositivo físico | [Roteiro T09b](camerax-android.md#6-roteiro-preparado-para-t09b--validação-em-aparelho-físico-android-ac6); estado da T09b no registro local de orquestração | **PENDENTE.** Há teste no AVD, não execução física. | Cumprir o roteiro da seção 6 e registrar aparelho, versão, ABI, permissões, cenários e resultados. |
| Pipeline de frames até o core | [T07 — pipeline YUV](frame-pipeline-poc.md); [T09a — CameraX](camerax-android.md); [T09c — BlazeFace](android-blazeface.md) | Conversão e invariantes foram exercitados no host; CameraX→JNI→Rust foi observado no AVD. A webcam no emulador validou detecção e controles, mas não é aparelho físico nem mede desempenho físico. | Confirmar câmera, orientação, range e pré-processamento no aparelho pela T09b; reportar limites sem extrapolar para qualidade/PAD/1:1. |
| Primeiro modelo de qualidade facial e inferência | [T10 — qualidade e verificação](quality-verification-poc.md), fixtures e modelos declarados em [`models/registry.toml`](../../models/registry.toml) | Inferência `BlazeFace`/eDifFIQA/SFace integrada e executada em host com 10 imagens de referência. eDifFIQA e SFace são `yellow`, `internal-poc`; não podem ser distribuídos como produto. | Substituir/regularizar modelos antes do MVP e repetir com modelos definitivos; medir no hardware alvo. |
| Prova de enrollment e verificação 1:1 | [T10](quality-verification-poc.md), [T05b — consistência e sanidade 1:1](runtime-eval-poc.md#5-consistência-entre-runtimes-e-sanidade-11-ac3-ac4) | Prova funcional offline em memória no host e fixtures limitadas. Matches genuínos não autorizam: sem PAD e risco de dispositivo a decisão permanece inconclusiva/rejeitada. Não é FAR/FRR de produto. | Integrar o caminho de captura e os sinais permitidos em plataforma; avaliar dados licenciados e representativos e calibrar limiares. |
| Benchmark inicial de latência e memória | [T06 — baseline host](perf-baseline-poc.md) e JSON bruto [`bench/results/T06/macos-aarch64.json`](../../bench/results/T06/macos-aarch64.json) | Reproduzível no Apple M1 Pro; budgets mobile e tiers `low`/`mid`/`high` continuam `pending`. Valores do host não predizem dispositivos Android/iOS. | Fazer medições físicas por estágio e fluxo em aparelhos de referência e atualizar budgets com evidência. |
| Avaliação inicial de runtime e aceleração | [T05b](runtime-eval-poc.md), [ADR-0011](../adr/0011-runtime-de-inferencia-poc.md), [ADR-0009](../adr/0009-spike-ios-ffi-runtimes-nnapi.md) | A decisão para o PoC é `tract` CPU. `ort` serviu de referência no host; LiteRT/ncnn/delegates foram comparados por documentação e tamanho de artefatos, sem benchmark de aceleração em aparelho. | Reavaliar `tract` e LiteRT em Android físico, em especial após medir CPU, RAM, térmica e modelos finais. |
| Registro de limitações e riscos | [auditoria de modelos/licenças](../models/LICENSE-AUDIT.md), [T12 — segurança offline](offline-security-poc.md), [T13 — avaliação biométrica](biometric-eval.md), ADRs 0001–0011 | Riscos, limites e decisões foram registrados. T12 é protótipo host-only; T13 prova contrato e aritmética com dados sintéticos; ambos não fecham risco operacional ou jurídico. | Executar pendências físicas, obter licenças e datasets apropriados, resolver riscos e aprovações antes de qualquer uso externo. |

| Critério de saída §15 | Evidência e avaliação | Estado | Ação restante |
|---|---|---|---|
| Fluxo demonstrável em dispositivo real | T09a/T09c comprovam integração em host/AVD; o [roteiro físico T09b](camerax-android.md#6-roteiro-preparado-para-t09b--validação-em-aparelho-físico-android-ac6) ainda não tem resultado físico. T10 executa qualidade e 1:1 separadamente no host. | **PENDENTE** | Validar em Android físico e declarar exatamente o que foi integrado. O estado atual não demonstra em aparelho físico o encadeamento câmera→qualidade→1:1. |
| Medições reproduzíveis | Há medições repetíveis no host para inferência/fluxo e tamanho por ABI; T13 possui fixture reexecutável, porém sintética. T09b e budgets mobile não possuem medições físicas. | **PARCIAL** | Repetir em aparelho físico por estágio, fluxo, amostra e condição documentados; não somar percentis de estágios. |
| Decisões sobre runtime/modelos documentadas | [ADR-0010](../adr/0010-excecao-modelos-yellow-no-poc-interno.md), [ADR-0011](../adr/0011-runtime-de-inferencia-poc.md), [registro](../../models/registry.toml) e [auditoria](../models/LICENSE-AUDIT.md). | **DOCUMENTADO, PROVISÓRIO** | Confirmar runtime e modelos em aparelho e resolver a situação jurídica dos modelos `yellow` antes do MVP. |

## 3. Ambientes e integração realmente demonstrada

| Ambiente | Evidência existente | O que essa evidência demonstra | O que não demonstra |
|---|---|---|---|
| Host macOS ARM64 (Apple M1 Pro) | T05b/T06/T10/T12/T13; fixtures locais; resultados brutos de benchmark e avaliador | Inferência, alinhamento, comparação 1:1, política, aritmética sintética e medidas de estágios em condições controladas no host. T12 verifica assinatura/rollback em memória/processo de teste. | Câmera móvel, concorrência da UI, consumo/térmica de SoC Android, autorização física, desempenho em tiers móveis ou PAD real. |
| Android AVD/API 35 ARM64 com câmera sintética | [T09a](camerax-android.md): histórico do pré-processador isolado, dimensões `480×640`, contador `10.740 → 10.807`; [T09c](android-blazeface.md): `30+300`, `p50/p95/p99 = 3.80/5.75/9.22 ms`, `480×432`, `29.3 FPS`, `Faces = 0`, erros/descartes `0/0`, PSS `71.9 MB` | T09a mediu historicamente `VultusSdk.preprocessFrame`. T09c mede o caminho atual `CameraX → EngineFrameAnalyzer → VultusEngine.analyzeFrame`, com BlazeFace; a série sintética não encontrou faces. | SoC Android físico, latência/RSS física, qualidade e verificação 1:1 no caminho da câmera. A série sintética não é a validação com webcam. |
| Android AVD com webcam | [T09c](android-blazeface.md) e resposta do usuário registrada na tarefa | Validação visual funcional: caixa acompanha o rosto, some fora do quadro e retorna após **Parar / Iniciar detecção**; nenhuma captura real foi salva. | Não há métricas numéricas de FPS/latência da webcam. A série `3.80/5.75/9.22 ms` pertence ao AVD sintético, não à webcam nem a aparelho físico. |
| Android compilado para ABI de aparelho | [T08](ffi-android.md): AAR `arm64-v8a` e `armeabi-v7a`, ELF e consumidor; APK/artefatos de T09a/c | Compilação cruzada, formato e tamanho dos artefatos e capacidade de empacotamento. | Instalação, execução ou captura física. |
| iOS Simulator ARM64 | [T11](ios-xcframework.md): XCFramework device+simulator, consumidor Swift e XCTest no iPhone 17 Pro Max simulado | Build iOS, FFI/SDK, contrato de frame e inferência BlazeFace com fixture/sintéticos no simulador. | Execução em iPhone físico, câmera AVFoundation física, qualidade, SFace, PAD ou 1:1. |
| iOS compilado para aparelho | [T11](ios-xcframework.md): slice `ios-arm64`, `LC_BUILD_VERSION = IOS`, link de consumidor genérico | Compilação e inspeção do slice de device. | Instalação, assinatura válida, execução física ou captura da câmera. A demo T11b local está bloqueada por assinatura. |

**Cadeia funcional:** A implementação atual de T09c em [`MainActivity.kt`](../../android/demo/src/main/kotlin/com/vultus/demo/MainActivity.kt) cria `VultusFrameAdapter(EngineFrameAnalyzer(engine))`; [`EngineFrameAnalyzer`](../../android/demo/src/main/kotlin/com/vultus/demo/VultusFrameAdapter.kt) delega a `VultusEngine.analyzeFrame`. A série de [`SessionMetricsCollector`](../../android/demo/src/main/kotlin/com/vultus/demo/SessionMetricsCollector.kt) mede, portanto, a duração dessa chamada de pré-processamento **e detecção BlazeFace**, descartando 30 sucessos e medindo os 300 seguintes. Isso é diferente do contador histórico da T09a, que chamava `VultusSdk.preprocessFrame` isoladamente sem inferência. T10 executa detecção, qualidade e extração/compare 1:1 com eDifFIQA e SFace em fixtures no host, com enrollment em memória. Essas provas são de ambientes distintos: não há evidência de uma única sessão, nem mesmo no emulador, que combine câmera, qualidade e 1:1. A demo T09c é **detecção**; não atribuir a ela avaliação de qualidade, PAD, reconhecimento ou autorização.

## 4. Medições, metas, modelos e licenças

### Metas e medições não são equivalentes

O plano §12 traz referências globais preliminares de `1.000 ms`, `150 MB` e `30 MB`, sem definir estágio, percentil, RSS/pico, ABI ou inclusão de modelos. A revisão do plano identifica essa ambiguidade; o [ADR-0006](../adr/0006-metas-performance-por-estagio-e-faixa.md) a converte em metas provisórias por estágio/faixa/componente. Em [`targets.toml`](../requirements/targets.toml), `frame_to_decision` p95 de `1.000 ms` em `mid`, `peak_rss_mb = 150` e limites de tamanho permanecem premissas marcadas como provisórias; latências móveis e aparelhos de referência estão `TBD`. Os budgets de T06 são ativos apenas para `host-dev` Apple M1 Pro. O p99 tem status informativo (`report`) porque `N=200` deixa duas amostras na cauda; não o tratar como gate equivalente a p50/p95.

Na [matriz de requisitos](../requirements/REQUIREMENTS.md), `REQ-CAP-002` é PoC/accepted, enquanto `REQ-CAP-003` (captura iOS AVFoundation) está na fase Beta; isso não autoriza transformar T11b em critério iOS físico de saída §15. `REQ-PRF-001/003/004/005` pedem metas, subcomponentes, RSS e tamanhos por faixa/ABI e estão aceitos para PoC, mas os targets móveis seguem pendentes. `REQ-QA-001` é MVP; `REQ-QA-002/003` são Alpha; `REQ-QA-004` fairness demográfica é Beta; `REQ-QA-009/010` pedem alinhamento metodológico. O avaliador T13 implementa aritmética e grupos em fixture sintética, não satisfaz avaliação demográfica representativa nem comprova essas métricas em campo.

| Medida / fonte | Ambiente, modelo, amostra e condição | Resultado documentado | Limite de interpretação |
|---|---|---|---|
| T05b — detecção→alinhamento→embedding, [resultado bruto](../../bench/results/T05b/macos-aarch64.json) | Apple M1 Pro macOS ARM64, release, CPU, `tract-onnx 0.23.11`, BlazeFace ONNX + SFace 2021dec; 20 warmups + 200 iterações alternando 10 fixtures | `tract` 1 thread: fluxo p50/p95/p99 `18.140/18.791/19.456 ms`; RSS máximo `194.0 MB`; carga a frio `32.01 ms` BlazeFace + `198.92 ms` SFace. | Bench do pipeline de inferência, não captura ao vivo. Não somar p95 de estágios: percentis não são aditivos. |
| T06 — budgets host | Apple M1 Pro macOS ARM64, `tract`, relatório diz warmup 20/`N=200` e mediana de 3 execuções; [JSON T06](../../bench/results/T06/macos-aarch64.json) registra `runs_count=1` | Baseline do relatório `detect_align_embed` p50/p95/p99 `18.246/18.738/19.247 ms` (p99 informativo), `process` peak RSS `194.109 MB`, `core_probe` stripped `13,442,816 B`, SFace instalado `38,696,353 B`. O JSON ligado registra uma execução p50/p95/p99 `18.371/19.015/19.204 ms` e RSS `192.469 MB`. | A mediana histórica do relatório não pode ser reconstruída apenas pelo JSON de uma execução; mantenho os dois valores com seus rótulos e não os apresento como a mesma amostra. RSS é `ru_maxrss` de processo isolado no macOS e inclui pico transitório do parser. |
| T10 — fluxo qualidade + 1:1, [relatório](quality-verification-poc.md) | Host Apple M1 Pro, release/`tract`, 10 imagens, 7 identidades, 3 pares genuínos, `N=48` verificações | Estágios p50/p95: detect `2.622/2.682 ms`; quality `9.442/9.678 ms`; align+embed `15.652/16.100 ms`; compare `0.002/0.003 ms`; total `27.692/28.425 ms`. 9 capturas aceitas, 1 reprovada por qualidade; 3/3 genuínos correspondem; 45/45 comparações impostoras não correspondem. | Amostra pequena e não representativa; T10 também registra execução consecutiva com p50 total `27.235 ms`, p95 `27.682 ms`. Sem PAD/risco; matches não aprovam. Não são taxas operacionais. |
| T07 — frame YUV e pipeline composto, [relatório](frame-pipeline-poc.md) e [JSON bruto](../../bench/results/T07/macos-aarch64.json) | Apple M1 Pro macOS ARM64, `tract` 1 thread, `YUV_420_888`/NV21, `Deg90`, espelhado, pré-filtro box `2×2`; JSON `runs_count=1`, sem N por métrica | JSON bruto: `frame_convert` p50/p95/p99 `0.425/0.452/0.466 ms`; fluxo detect→align→embed YUV `18.327/18.952/19.512 ms`; em 640×480 p95 `0.489 ms`, em 1920×1080 `0.452 ms`. | É conversão de frames sintéticos/fixtures no host, não captura móvel. O relatório T07 §4 traz valores `0.423/0.446 ms` e `18.498/19.102/19.583 ms`, divergentes do JSON versionado. Para esta consolidação prevalece o dado bruto com unidade em microssegundos convertido para ms; a divergência fica registrada para reconciliação editorial. |
| T08 — tamanho Android | AAR release, tamanhos extraídos do ZIP e ELF; `arm64-v8a` e `armeabi-v7a`; sem pesos no AAR | SO arm64 `15,462,312 B` instalado / `5,611,798 B` compactado; SO armv7 `9,254,316 B` / `4,642,689 B`; AAR duas ABIs `10,275,782 B` download e `24,738,597 B` descompactado. Envelope single-ABI reportado `5,631,905 B` compactado / `15,484,281 B` instalado. | Medida de artefato compilado, não APK final com pesos ou custo de download total. Pesos são externos e não entram no AAR. |
| T09a — pré-processamento isolado (histórico) | `Vultus_API_35`, Android 15/API 35 ARM64, versão T09a e câmera frontal sintética; duas leituras em 17/12 | Contador `10,740 → 10,807`, dimensões `480×640`, chamada histórica `VultusSdk.preprocessFrame`. | Não é a medição da demo detector-backed T09c; não é N=300, não mede p99, memória ou térmica, e não é aparelho físico. |
| T09c — chamada atual com detector | AVD `Vultus_API_35`, Android 15/API 35 ARM64, câmera virtual `emulated`; `30` sucessos de warmup + `300` medições de `VultusEngine.analyzeFrame` | `p50/p95/p99 = 3.80/5.75/9.22 ms`, FPS processado `29.3`, `480×432`, `Faces = 0`, erros/descartes observáveis `0/0`, PSS total `71.9 MB`. | Série exclusivamente do AVD sintético, sem faces; **separada** da webcam0. Não representa aparelho físico. Métrica cobre preprocessamento + inferência BlazeFace síncrona, não qualidade/embedding/1:1 nem fluxo total de captura. |
| T11 — iOS XCFramework | Host macOS, slice release device e simulator ARM64 | Staticlib device `27,151,352 B` (`25.89 MiB`); simulator `26,694,480 B` (`25.46 MiB`); XCFramework `53,851,967 B` (`51.36 MiB`); consumidor linkado `16.29/16.09 MiB`. | Tamanho de build iOS, não medição de instalação/executável em iPhone nem modelo incluído. Apenas BlazeFace; pacote não leva pesos. |
| T13 — avaliação biométrica sintética | CLI offline; dataset sintético `1.0.0`, modelo `synthetic-score-v1`, `host-fixture`, sem imagens; 9 tentativas, thresholds verificação/PAD `0.5` | FAR `1/2`, FRR `1/3`, EER interpolada `0.4`; APCER `1/2` para `screen_replay` e `0/1` para `printed_photo`; BPCER `1/4`; ACER `0.375` e `0.125`; FTA `1/9`, FTE `1/4`. Grupos: FRR `cohort-a = 1/2`, `cohort-b = 0/1`; par impostor misto atribuído uma vez a `unknown`; FTE `unknown` sem população é indisponível. | Prova da aritmética/contrato apenas: sem inferência, imagens, população representativa, calibração, equidade ou desempenho de campo. Grupos são rótulos sintéticos genéricos, não avaliação demográfica normativa. |
| T12 — resultado offline | Host; chaves/desafios sintéticos e em memória | Prova criptográfica e de fluxo de replay/rollback no processo de teste. | Não é Android Keystore, Play Integrity, App Attest, atestação de produção ou teste móvel. |

Não somei p50/p95/p99 de estágios para derivar um p95 de fluxo: a soma de quantis individuais não determina o quantil da soma. T05b/T06/T10 medem também compostos de forma independente. `frame_to_decision`, `time_to_accepted_capture`, consumo de bateria, térmica móvel e qualidade/embeddings/PAD em dispositivo permanecem sem medição física no registro versionado.

### Modelos e distribuição

O catálogo e a auditoria ([`models/registry.toml`](../../models/registry.toml), [`models/manifest.toml`](../../models/manifest.toml), [auditoria de licenças](../models/LICENSE-AUDIT.md)) indicam BlazeFace Short-Range `green`/Apache-2.0 (`425,659 B`); eDifFIQA-Tiny `yellow`/uso `internal-poc` (`7,272,678 B`); SFace 2021dec `yellow`/`internal-poc` (`38,696,353 B`). O registro informa SHA-256 e fonte. A exceção [ADR-0010](../adr/0010-excecao-modelos-yellow-no-poc-interno.md) proíbe distribuir pesos `yellow` em pacote, aplicativo de terceiros, release ou demonstração externa; a licença/dados de treino precisam ser regularizados antes do MVP. Pesos baixados ficam em cache local ignorado pelo Git, não no checkout rastreado.

O [ADR-0008](../adr/0008-licenca-previa-modelos-e-protecao-pesos.md) exige auditoria e estratégia de proteção/entrega separada para pesos avançados; [ADR-0001](../adr/0001-repositorio-privado-e-licenca.md) mantém licença proprietária/“all rights reserved” enquanto a decisão jurídica de publicação está aberta. Isto não equivale a autorização para distribuição. O AAR Android medido não contém pesos: seu envelope single-ABI é `5.37 MiB` compactado, mas o SFace do experimento host mede `36.90 MB` e não pode ser distribuído sob a exceção atual; o limite provisório de `30 MB` não é evidência de que o pacote completo caiba.

[ADR-0011](../adr/0011-runtime-de-inferencia-poc.md) escolhe `tract` CPU para o PoC e mantém `ort` como referência no host: no host, `tract` 1 thread teve `18.14 ms` p50 no fluxo detect→align→embed, contra `23.24 ms` para ORT multi-thread e `39.22 ms` para ORT 1 thread. A alternativa ORT oferece delegates, mas o artefato oficial Android `arm64-v8a` medido em T05b pesa `32.62 MB` antes de modelos e bindings. LiteRT (`5.66 MB` CPU + `3.26 MB` GPU em `arm64-v8a`) e ncnn (`5.72 MB` CPU ou `10.55 MB` com Vulkan) são menores nas distribuições oficiais examinadas, mas a integração, conversão/formatos, dependências nativas e delegates não foram validados em aparelho neste PoC. As licenças dos runtimes não resolvem as licenças dos pesos/dados. T08/T09c provam a distribuição do runtime/core sem peso e a execução de BlazeFace no emulador; nenhuma aceleração GPU/NPU ou NNAPI foi medida em aparelho. NNAPI não é base para a estratégia Android 15+.

Na FFI, [ADR-0009](../adr/0009-spike-ios-ffi-runtimes-nnapi.md) registra a escolha de C ABI enxuta com JNI manual no Android: os protótipos host compararam C ABI e UniFFI na mesma entrada, e o protótipo UniFFI adicionou cópias/serialização e dependência JNA/MPL-2.0 fora da allowlist atual; a solução adotada evita `libc++_shared`, mantém o core sem dependência de plataforma e passa buffers por interface síncrona. São resultados de protótipo no host, não medições de câmera física.

## 5. Riscos prioritários, bloqueios e roteiro físico T09b

| Prioridade / risco | Impacto | Evidência atual | Ação para encerramento |
|---|---|---|---|
| P0 — falta prova em Android físico (bloqueia saída PoC) | Não se demonstrou captura, preprocessamento e detecção BlazeFace em aparelho real, nem há medidas mobile. | T09b pendente; T09c é AVD, com sintético e webcam em sessões distintas. | Executar a seção 5.1; guardar registro mínimo e atualizar este veredito após revisão independente. |
| P1 — pipeline completo não integrado em câmera | Não há demonstração única de câmera→qualidade→1:1; as provas de T09c e T10 são separadas. | T09c é detecção no AVD; T10 é qualidade/1:1 host-only. | Registrar como limite da prova física atual. Para afirmar fluxo integral em etapa posterior, implementar/integrar e medir com escopo aprovado. |
| P1 — modelos `yellow` | Impede distribuição e invalidaria alegações de produto baseadas nos modelos atuais. | Auditoria e ADR-0010; `ediffiqa` e SFace `internal-poc`. | Parecer/licença compatível, dados próprios consentidos ou substitutos `green`; repetir avaliação. |
| P1 — avaliação não representativa | FAR/FRR/EER e PAD observados na fixture não estimam risco real, equidade, fraude nem calibração. | T13 sintética; T10 com 10 imagens/7 identidades. | Protocolo e datasets licenciados/representativos, grupos adequados, amostra e intervalos de confiança, separação calibração/teste, PAD e revisão especializada. |
| P1 — memória e runtime mobile | Host atingiu ~194 MB de RSS ao carregar SFace; Android tiers e aceleração não medidos. | T05b/T06 e ADR-0006/0011. | Medir no aparelho, com carga de câmera/UI e modelos alvo; avaliar alternativa/quantização ou LiteRT se necessário. |
| P1 — assinatura iOS | Demo com AVFoundation não instalada/executada em iPhone; bloqueio de T11b não muda o critério Android. | T11 tem simulador e slice de compilação device; T11b escalada por assinatura. | Resolver assinatura para a demo iOS em tarefa separada; não tratar como pré-condição T09b. |
| P2 — resultado offline host-only | Não comprova vínculo com hardware Keystore/atestado ou operação real no dispositivo. | T12 documenta protótipo de processo e store de confiança de teste. | Integrar Keystore/atestado e revisão do ciclo de vida antes de qualquer alegação de assurance físico. |

### 5.1 Procedimento executável para a T09b

Este roteiro valida a demo atual detector-backed da T09c em aparelho físico: CameraX → `EngineFrameAnalyzer` → `VultusEngine.analyzeFrame` (preprocessamento + detecção BlazeFace). Ele segue as pré-condições CameraX do [roteiro T09a](camerax-android.md#6-roteiro-preparado-para-t09b--validação-em-aparelho-físico-android-ac6) e os cenários já confirmados no [relatório T09c](android-blazeface.md), atualizando o caminho de medição para a implementação atual. A validação não inclui qualidade, PAD, embeddings, enrollment ou 1:1.

**Pré-condições e preparação**

1. Usar aparelho Android físico com ABI `arm64-v8a` ou `armeabi-v7a`, tela/câmera funcionais, depuração USB autorizada, ambiente Android/JDK da tarefa e câmera disponível. Não usar AVD para preencher a prova física. Obter autorização explícita do proprietário para instalar a demo e usar a câmera, e consentimento de qualquer pessoa que apareça na prévia. Não capturar nem guardar foto/vídeo.
2. No host, selecionar o dispositivo localmente e consultar modelo, Android e ABI. O serial é apenas parâmetro local do ADB e não entra no registro:

   ```bash
   ADB="$HOME/Library/Android/sdk/platform-tools/adb"
   "$ADB" devices -l
   export VULTUS_ADB_SERIAL="<SERIAL_DO_APARELHO>"
   "$ADB" -s "$VULTUS_ADB_SERIAL" shell getprop ro.product.model
   "$ADB" -s "$VULTUS_ADB_SERIAL" shell getprop ro.build.version.release
   "$ADB" -s "$VULTUS_ADB_SERIAL" shell getprop ro.product.cpu.abilist
   ```

3. Preparar o modelo distribuível documentado e gerar o APK detector-backed atual:

   ```bash
   cargo xtask fetch-models --only blazeface-short-range-tflite
   cargo xtask convert-models
   bash android/scripts/provision-model.sh
   ANDROID_HOME="$HOME/Library/Android/sdk" JAVA_HOME="$HOME/.sdkman/candidates/java/21.0.4-tem" cargo xtask android
   ANDROID_HOME="$HOME/Library/Android/sdk" JAVA_HOME="$HOME/.sdkman/candidates/java/21.0.4-tem" gradle -p android :demo:assembleDebug --no-daemon
   ```

4. Antes de instalar, verificar se já existe uma instalação do pacote. Se existir, **parar sem instalar, atualizar, limpar ou remover**; retomar apenas com plano explícito autorizado que preserve os dados e a instalação preexistente. Se estiver ausente, instalar apenas após a autorização do proprietário e sem opção de substituir:

   ```bash
   # Usar somente em aparelho de teste com um único perfil (usuário 0).
   users=$("$ADB" -s "$VULTUS_ADB_SERIAL" shell pm list users) || exit 1
   if [ "$(printf '%s\n' "$users" | grep -c 'UserInfo{')" != 1 ] ||
      ! printf '%s\n' "$users" | grep -q 'UserInfo{0:'; then
     echo "Perfis não confirmados como exclusivos do usuário 0. Pare sem instalar."
     exit 1
   fi
   packages=$("$ADB" -s "$VULTUS_ADB_SERIAL" shell pm list packages -u --user 0) || exit 1
   if ! printf '%s\n' "$packages" | grep -Fxq 'package:android' ||
      printf '%s\n' "$packages" | grep -Fxq 'package:com.vultus.demo'; then
     echo "Consulta inconclusiva ou pacote já registrado. Pare sem alterar a instalação ou os dados."
     exit 1
   fi
   "$ADB" -s "$VULTUS_ADB_SERIAL" install android/demo/build/outputs/apk/debug/demo-debug.apk
   ```

**Cenários e critério de parada**

- Abrir a demo: deve permanecer aguardando ação até o toque explícito; conferir a explicação, a permissão de câmera e que não solicita câmera automaticamente. Conceder permissão explicitamente antes de iniciar.
- Negar permissão inicialmente e confirmar estado de negação; se disponível, negar permanentemente e conferir orientação para Ajustes; conceder depois em Ajustes e iniciar explicitamente.
- Com câmera ativa, confirmar prévia frontal, contagem crescente, dimensões upright e latência em ms. Com uma face consentida no quadro, conferir caixa e confiança alinhadas durante rotação e mudança de posição. Ao sair do quadro, `Faces` deve voltar a `0` e a caixa desaparecer. Parar, confirmar que câmera/prévia/análise cessam e a caixa limpa; iniciar detecção de novo, confirmar reinício limpo de contadores e caixa e repetibilidade da análise.
- Testar rotações `0°/90°/180°/270°`, pausa via HOME por 2 s e retorno/retomada; não aceitar callback antigo ou reabertura automática. Confirmar orientação/espelhamento único e verificar `YuvRange.FULL` como hipótese, inclusive cor e alinhamento.
- Na medição atual, a UI coleta `30` sucessos de aquecimento e os `300` seguintes. `System.nanoTime()` envolve apenas `VultusEngine.analyzeFrame`: reportar p50/p95/p99 em ms, FPS processado, resolução upright, erros e descartes observáveis. Essa duração contém preprocessamento YUV e inferência BlazeFace; não é somente o estágio `preprocessFrame`, não inclui qualidade/embedding/1:1 e não representa o fluxo interativo completo. A série sintética AVD já registrada (`3.80/5.75/9.22 ms`, `Faces = 0`) é comparação histórica separada, não meta nem resultado do aparelho.
- Se a caixa ficar desalinhada, `Faces` não zerar, reinício preservar estado anterior, câmera não liberar, permissão for ignorada, aparelho aquecer de forma anormal ou surgir persistência/log pessoal, parar a sessão e registrar falha sem continuar a coleta.
- O protocolo T09a de `VultusSdk.preprocessFrame` isolado é evidência histórica de uma etapa diferente; medi-lo agora exigiria instrumentação própria e uma sessão distinta. Não misturar nem rotular essa amostra como a métrica `analyzeFrame` da demo atual.
- Antes e depois da sessão contínua, os comandos já documentados capturam memória/térmica/bateria; preservar apenas valores resumidos:

   ```bash
   "$ADB" -s "$VULTUS_ADB_SERIAL" shell dumpsys meminfo com.vultus.demo
   "$ADB" -s "$VULTUS_ADB_SERIAL" shell dumpsys thermalservice
   "$ADB" -s "$VULTUS_ADB_SERIAL" shell dumpsys battery
   ```

**Registro mínimo sem dados pessoais:** data/hora; fabricante/modelo, Android, ABI; versão/hash do APK e commit-base; resolução entregue; estado inicial/permissões; caixa/alinhamento, caso sem face, parada e reinício; cenários concluídos/falhos; aceitações, erros e descartes; warmup/N; latências p50/p95/p99; FPS processado; RSS/PSS, estado térmico e bateria antes/depois; observações e ponto de parada. Não registrar serial, identidade do operador, nomes de pessoas, imagens, frames, templates, scores de identidade ou logs biométricos.

**Encerramento da instalação descartável:** só encerrar removendo o pacote se ele estava ausente na checagem prévia, foi instalado para esta sessão e o proprietário autorizou essa limpeza. Nunca executar `pm clear`; não remover nem limpar instalação/dados preexistentes. Se a limpeza não foi autorizada, apenas parar a captura e manter a instalação sem alterar seus dados.

   ```bash
   "$ADB" -s "$VULTUS_ADB_SERIAL" shell am force-stop com.vultus.demo
   # Executar somente nas condições de encerramento acima e com autorização.
   "$ADB" -s "$VULTUS_ADB_SERIAL" uninstall com.vultus.demo
   ```

**Atualização do veredito:** anexar ao registro T09b apenas os resumos acima, linkar evidência versionada, repetir conferência independente e atualizar a tabela da seção 2. Um teste parcial, falha, build apenas, execução no emulador ou ausência de instrumento preserva **PENDENTE**. Uma T09b física aprovada pode encerrar a prova de captura + preprocessamento + detecção BlazeFace nessa demo, mas não autoriza declarar a cadeia completa de câmera→qualidade→1:1 sem integração e evidência física correspondentes. iOS físico não é requisito adicional para saída §15.

## 6. Procedência, reexecução e itens fora do Git

Os números da seção 4 foram conferidos manualmente contra os relatórios e dados brutos versionados citados em cada linha. T05b, T06, T08, T10, T11, T12, T13 e T09a/T09c são **resultados históricos registrados**; não os apresento como reexecutados nesta consolidação. A única reexecução de avaliação offline feita para esta tarefa foi:

```text
$ cargo xtask eval --input bench/eval/synthetic-v1.json --output /tmp/vultus-t14-synthetic-report.json
relatório agregado escrito; tentativas avaliadas: 9
$ python3 -c 'import json; from pathlib import Path; a=json.loads(Path("/tmp/vultus-t14-synthetic-report.json").read_text()); b=json.loads(Path("bench/eval/synthetic-report.json").read_text()); print("JSON_SEMANTIC_MATCH=" + str(a == b)); print("attempts=" + str(a["attempts_evaluated"]) if "attempts_evaluated" in a else "top_level=" + ",".join(sorted(a.keys())))'
JSON_SEMANTIC_MATCH=True
top_level=limitations,metadata,operational,pad,report_version,thresholds,verification
```

A saída temporária correspondeu semanticamente ao JSON versionado `bench/eval/synthetic-report.json`. O conteúdo continua sintético; a reexecução valida determinismo/contrato da CLI, não biometria real.

Na consolidação local, `docs/reports/ios-camera.md`, `ios/Demo/` e o registro local de orquestração da T11b estão fora do Git. São materiais locais da T11b, atualmente bloqueada por assinatura; não são ligados como prova reproduzível nem entram na base desta conclusão. Pesos em `models/cache/` também são excluídos do versionamento; comandos e hashes nos manifests permitem provisioná-los, sujeitos a disponibilidade/licença. As referências locais clicáveis deste relatório apontam para arquivos versionados no checkout, não para esses itens locais. `docs/orchestration/STATUS.md` e alguns relatórios estão modificados no workspace por trabalho paralelo; foram lidos como estado local e não alterados por esta tarefa.

## 7. Limitações e próxima decisão

Este documento é preliminar. A aprovação documental da T14 não equivale à aprovação da saída do PoC. Atualizar o veredito somente depois de prova física revisada e das medições que essa prova realmente conseguir sustentar. Ainda será necessário confirmar integração do fluxo desejado, modelos distribuíveis, qualidade/PAD e calibração em dados licenciados e representativos, comportamento em aparelhos low/mid/high, aceleração, memória, segurança física e distribuição. Nenhuma evidência reunida aqui declara certificação, fairness, autenticação segura em produção ou prontidão do SDK.
