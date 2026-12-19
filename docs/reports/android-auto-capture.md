# Relatório — Captura automática Android com o core T15 (T16)

**Data:** 2026-12-19\
**Escopo:** integração experimental da `AutoCaptureSession` (T15, [`docs/specs/auto-capture.md`](../specs/auto-capture.md)) à demo Android (`com.vultus.demo`) via Kotlin → JNI → Rust, com CameraX e BlazeFace detector-only, sem SFace, PAD, reconhecimento, autenticação, cadastro ou persistência.\
**Referências:** [`REQ-CAP-001`](../requirements/REQUIREMENTS.md), `REQ-CAP-002`, `REQ-CAP-004`, `REQ-CAP-006`–`REQ-CAP-009`, [`ADR-0010`](../adr/0010-excecao-modelos-yellow-no-poc-interno.md), relatórios [T08](ffi-android.md), [T09a](camerax-android.md), [T09c](android-blazeface.md) e [`poc-exit.md`](poc-exit.md).\
**Limitação explícita:** nada foi executado em aparelho físico (T09b continua **PENDENTE**) nem com webcam. O emulador mostra só a cena sintética, sem rosto. O caso positivo com rosto real usa uma fixture licenciada injetada pelo adaptador, não a câmera.

---

## 1. O que foi entregue

| Camada | Arquivos | Papel |
|---|---|---|
| Rust (ponte) | `crates/vultus-ffi/src/auto_capture_bridge.rs`, wrappers em `jni_bridge.rs` | Registro de sessões por handle `i64` e tokens de seleção opacos. Valida primitivos e codifica eventos em `long[]` versionado. Toda regra de estado, tentativa, prazo e seleção é do core T15. |
| SDK Kotlin | `android/vultus-sdk/.../AutoCapture.kt`, externs em `VultusModels.kt` | API aditiva: `AutoCaptureSession`, `AutoCaptureConfig`, `CaptureObservation`, `QualityAssessment`, `CaptureIssue`, `CaptureState`, `CaptureEvent`, `CaptureUpdate`, `SelectionToken`. Decodificador com limites. |
| Demo | `android/demo/.../autocapture/{FramingHeuristic,AutoCaptureCoordinator,AutoCaptureBinding}.kt`, hook em `CaptureSessionController`, `MainActivity`, `strings.xml` | Modo explícito, heurística geométrica experimental, consumidor do frame selecionado e ciclo de vida. |
| Gate | `xtask/src/android.rs` | Exige os 8 símbolos JNI novos em `.dynsym` arm64-v8a e armeabi-v7a. |

### 1.1 Contrato Kotlin/JNI

- **Funções JNI:**
  - `nativeAutoCaptureCreate(maxAttempts, sessionTimeoutMs, minQualityScore, startedAtNs) → handle`;
  - `Observe(handle, kind, score, issues[], nowNs)`, `AdvanceTime(handle, nowNs)`, `CompleteProcessing(handle, token, nowNs)` e `RecordProcessingFailure(handle, token, issues[], nowNs)`, que devolvem `long[]`;
  - `State(handle)`, `Close(handle)` (idempotente) e `LiveCounts()` (diagnóstico de vazamento).
- **Layout `long[]` v1:** `[1, token (0 = sem seleção), nEventos, evento…]`. O evento é `[tipo, ts, payload]`, e o estado é `[código, aux, nIssues, issues…]`. O Kotlin rejeita versão, contagem (>16), código ou tipo desconhecidos e dados excedentes com `VLT_INVALID_CAPTURE_STATE`.
- **Sem aprovação booleana:** `SingleFace` sempre carrega um `QualityAssessment`. A ponte marca a origem como `SignalOrigin::Heuristic`, e o `QualityGate` nativo decide.
- **Tokens:** contador de processo, nunca ponteiro e nunca reutilizado. Um token de outra sessão viva é passado ao core com o `SelectionId` real, e o core o rejeita. Um token desconhecido, de sessão fechada ou descartado (cada sessão guarda os 16 mais recentes) é rejeitado na ponte com o mesmo `VLT_INVALID_CAPTURE_STATE`.
- **Limites:**
  - até 16 issues por chamada;
  - até 64 sessões abertas;
  - score validado por `Score::new`;
  - timestamps negativos rejeitados;
  - `CaptureConfig::new` sem limites novos.
- **Locks:** `SESSIONS` nunca é mantido enquanto outro lock é tomado. A ordem é entrada → `TOKENS`, inclusive no `close`. O `close` marca `closed` sob o lock da entrada e só então remove os tokens. Uma chamada em voo termina, e as seguintes recebem erro tipado. Nenhum token sobrevive ao fechamento.
- **`unsafe`:** só os `#[allow(unsafe_code)]` de assinatura `extern "system"` / `#[unsafe(no_mangle)]`, exigidos pela convenção atual. Nenhum bloco `unsafe {}` novo, e a captura não toca buffers de imagem na ponte. Panics continuam capturados pelo `VultusErrorPolicy`.

### 1.2 Heurística geométrica (experimental, só na demo)

`FramingHeuristic` recebe `facesDetected`, a caixa top do BlazeFace em pixels upright do recorte analisado (o mesmo usado pelo overlay) e as dimensões upright.

| Entrada | Observação |
|---|---|
| 0 faces | `NoFace` (o core orienta `FACE_OUT_OF_FRAME`) |
| > 1 face | `MultipleFaces` |
| 1 face, caixa ou dimensões inválidas (NaN, ∞, ≤ 0, totalmente fora) | **nenhuma observação**: só `advanceTime`, com UI "Avaliação de enquadramento indisponível" |
| 1 face válida | `SingleFace(QualityAssessment(score, issues))` |

- **`FACE_OUT_OF_FRAME`:** a caixa cruza a margem `edgeMarginRatio` (0,02) ou `|centroX − 0,5| > 0,15` ou `|centroY − 0,5| > 0,20`. A dica para o texto é "Centralize".
- **`INADEQUATE_DISTANCE`:** `largura/W < 0,25` ("Aproxime-se") ou `> 0,70` ("Afaste-se").
- **Pontuação de enquadramento:** `1 − max(dx/0,15, dy/0,20, |r − meio|/meia-faixa)` em [0, 1]. Vale 1 no ideal e 0 exatamente num limite. Corte da demo: 0,30. Acima do limite com pontuação < 0,30, o core orienta `QUALITY_BELOW_THRESHOLD` ("Ajuste o enquadramento").
- **Comparações inclusivas:** o valor exatamente no limite passa. Os limites são configuráveis (`FramingConfig`) e **não são limiares de produto**.
- **Fora do escopo:** a confiança do detector **nunca** é lida. Iluminação, movimento, olhos, pose e brilho não são avaliados nem inventados.

### 1.3 Ciclo de vida e frame selecionado

- **Início explícito:** o seletor de modo fica desativado durante a captura, e o botão "Iniciar captura automática" reaproveita o fluxo de permissão atual.
- **Ordem de bind (`CameraBindGuard`, R1 da MSG-007):**
  - ativação da sessão de câmera → (modo automático) `AutoCaptureCoordinator.start`, que devolve `false` se a sessão nativa não abrir → nova checagem de que câmera e sessão automática continuam ativas → `bindToLifecycle`;
  - **falha ao abrir a sessão nativa:** nenhum bind, o controlador vai a `ANALYSIS_ERROR` e a câmera é liberada;
  - **bind que lança exceção:** `fail(geração)` fecha a sessão automática daquela geração, o controlador vai a `ANALYSIS_ERROR` e o analisador é removido;
  - nos dois casos, frames e ticks posteriores são ignorados até um novo toque explícito;
  - um resultado obsoleto (parada antes do bind) não abre sessão nem libera a câmera, que pode pertencer a uma sessão mais nova.
- **UI só com o estado vigente (`LatestStatePublisher`, R2):** controlador e coordenador apenas sinalizam mudança. A tarefa postada na thread principal relê `currentState()` quando executa e agrupa notificações pendentes. Um snapshot atrasado da análise ou do ticker não sobrescreve parada, reinício ou estado terminal.
- **Hook:** `analyzeCloseable(..., onAnalyzed)` roda o hook só para frame aceito da sessão ativa, **antes** do `finally` que fecha o `ImageProxy`. Falhas no hook não alteram a detecção. Sem hook (modo contínuo), o caminho é idêntico ao anterior.
- **Consumidor:** na seleção, `FrameIntegrityConsumer` repreprocessa os mesmos planos e compara digest do tensor e dimensões. É um dado não biométrico, não exibido nem logado. Coincidência → `completeProcessing(token)`; falha ou exceção → `recordProcessingFailure(token)`.
- **Relógio:** `System.nanoTime()` é lido dentro do lock do coordenador, de modo que frames e ticker chegam em ordem monotônica. Um ticker de 200 ms (`ScheduledExecutorService` próprio) aplica o timeout sem depender de frames.
- **Terminal** (`Captured`, `TimedOut`, `AttemptsExhausted`, erro): fecha a sessão nativa e libera a câmera. "Nova captura automática" cria outra sessão.
- **Parada, pausa e rotação:** fecham a sessão de forma idempotente e mostram o motivo. A rotação **não** reinicia a captura automática sozinha. A detecção contínua mantém a retomada da T09c.
- **Callbacks antigos:** frame, ticker ou resposta de geração anterior ou após o fechamento são ignorados. Uma resposta rejeitada pelo core (obsoleta, repetida, estranha, após timeout) não altera a seleção corrente.

Configuração da demo (não é de produto): `maxAttempts = 3`, `sessionTimeoutMs = 20 000`, `minQualityScore = 0,30`.

---

## 2. Evidências por camada

### 2.1 Host Rust (`cargo test --offline --locked -p vultus-ffi`)

`tests/auto_capture_bridge.rs`, 7 testes, todos `ok`. Cobrem:
- sequência ausência → múltiplas → desalinhada → abaixo do corte → **igual ao corte** (única seleção) → repetidos, com eventos codificados na ordem exata;
- A após B, token estranho de sessão viva, repetido, de sessão fechada e valores 0/−1/`i64::MAX`;
- falha, esgotamento, timeout exato com e sem frames e durante o processamento, token inválido após timeout;
- limpeza de feedback de baixa qualidade para ausência;
- validação de valores e regressão de relógio sem mutação;
- registros que voltam ao valor base após 200 sessões, histórico de tokens limitado e limite de sessões;
- corrida `observe`/`failure` × `close` com threads (50 rodadas), sem panic, deadlock ou token remanescente.

### 2.2 JVM/JNI real (`bash android/jvm-jni-test/run.sh`)

`AutoCaptureJniTest` usa o `classes.jar` do AAR e a `.so` do host. Repete as provas do 2.1 pela API Kotlin, inclui handle fechado e duplo `close`, corrida com `close` em 3 threads (30 rodadas) e exige `LiveCounts` de volta ao valor base. O caminho do adaptador usa BlazeFace real e fixtures externas licenciadas (`id01_a.jpg`, `id02_a.jpg`, domínio público, [`PROVENANCE.toml`](../../bench/fixtures/faces/PROVENANCE.toml)):

```
AUTO_CAPTURE_JNI_OK empty:GUIDING:FACE_OUT_OF_FRAME pair:GUIDING:MULTIPLE_FACES shifted:GUIDING:FACE_OUT_OF_FRAME centred:CAPTURED: repeat0:CAPTURED: repeat1:CAPTURED: repeat2:CAPTURED: liveSessions=0 liveTokens=0
```

Esse caminho comprova:
- uma única entrega;
- consumidor executado com o frame aberto (`closeCount == 0`) e confirmação do digest;
- `ImageProxy` simulado fechado exatamente uma vez por frame;
- uma tentativa consumida.

As cenas desalinhada, múltipla e vazia são composições das fixtures num canvas cinza, todas analisadas pelo BlazeFace real.

### 2.3 JUnit da demo (`:demo:testDebugUnitTest`)

38 testes, 0 falhas: 14 anteriores e 24 novos.
- `FramingHeuristicTest` (8): limites diádicos exatos e ±1 px em largura, centro X/Y e margem, issues combinadas, entradas inválidas sem observação e validação de `FramingConfig`.
- `AutoCaptureCoordinatorTest` (11), com backend que só devolve respostas roteirizadas (as regras de captura são provadas no 2.1 e no 2.2):
  - a confiança não altera a observação;
  - avaliação inválida → só `advanceTime`;
  - consumidor antes do `close` e conclusão com o mesmo token;
  - falha do consumidor → `recordProcessingFailure`;
  - geração antiga e rejeição nativa são ignoradas;
  - ticker com timeout sem frames, uma única vez;
  - parada, rotação, pausa e reinício idempotentes;
  - erro nativo e falha de abertura;
  - interrupção por rotação exibida após recriação;
  - hook apenas para frame aceito da sessão ativa, com fechamento único em permissão negada, sucesso, erro do SDK, exceção do hook, falha de extração e sessão antiga.
- `AutoCaptureBindingTest` (5):
  - sessão nativa que falha ao abrir → **zero binds**, controlador fora de captura, frame/tick posteriores ignorados;
  - bind que falha → sessão nativa fechada uma vez, **zero sessões automáticas ativas**, frame/tick tardios sem efeito e retomada só por novo início explícito;
  - bind obsoleto sem sessão nem bind, e modo contínuo sem sessão nativa;
  - entrega invertida (análise → parada, ticker → reinício, geração antiga → terminal) renderiza apenas o estado vigente;
  - agrupamento de notificações.

### 2.4 Emulador `Vultus_API_35` (sintético, `emulator-5554`, `arm64-v8a`, API 35)

Iniciado por `android/scripts/avd-webcam.sh synthetic` (não estava em execução). As ações foram autorizadas na MSG-005.

- **Instalação:**
  - `adb install -r demo-debug.apk` → `Success`;
  - `firstInstallTime=2026-12-17 12:45:37` preservado e `files/vultus-models/blaze_face_short_range.onnx` mantido;
  - pacote temporário `com.vultus.demo.test` instalado.
- **Instrumentado determinístico:**
  - comando: `am instrument -w -e class com.vultus.demo.AutoCaptureInstrumentedTest com.vultus.demo.test/android.test.InstrumentationTestRunner` → `OK (2 tests)`;
  - teste 1: fixture → adaptador → BlazeFace (`.so` ARM64) → heurística → sessão nativa → consumidor → `Captured`, uma entrega, frame aberto durante o consumo, `LiveCounts` no valor base;
  - teste 2: timeout sem frames com o relógio monotônico do aparelho;
  - primeira tentativa sem `-e class`: o runner legado varreu todo o classpath na thread principal e o processo foi encerrado por ANR (sinal 3). A segunda falhou porque o diretório criado pelo `shell` não era acessível ao app. Corrigido com `chmod 0777` apenas no diretório `t16` criado nesta execução.
- **Limpeza (executada inclusive nas falhas, via `trap`):**
  - fixture e diretório `t16` removidos, `com.vultus.demo.test` desinstalado;
  - dados da demo intactos;
  - os diretórios `Android/data/com.vultus.demo/files` (vazios) foram criados nesta execução pelo `mkdir -p` e permaneceram, conforme a instrução de remover só a fixture.
- **Smoke manual sintético** (somente textos da UI e capturas de tela temporárias, apagadas em seguida):
  - modo automático → "Pronta para iniciar" → início → "Ajuste necessário / Posicione o rosto na moldura / Tempo restante: 16 s";
  - após 20 s, "Tempo esgotado" e câmera liberada (`Active Camera Clients: []`);
  - "Nova captura automática" → nova sessão;
  - Parar → "Captura interrompida / Captura parada pelo usuário", câmera liberada;
  - HOME → "O app saiu de primeiro plano…", câmera liberada e sem retomada;
  - rotação durante a sessão → câmera liberada, sem retomada, "A rotação encerrou a sessão". O primeiro teste de rotação revelou um crash de inicialização (`lateinit autoCard`), corrigido e revalidado sem entradas no buffer de crash.
- **Permissão:**
  - `pm revoke` → "Iniciar captura automática" → diálogo do sistema → "Don't allow" → "Permissão bloqueada";
  - permissão restaurada com `pm grant`: `CAMERA granted=true`, como antes do teste. A negação acrescentou a flag `USER_FIXED`; o orquestrador a removeu para voltar ao estado inicial (MSG-007). As flags finais (`USER_SET|USER_SENSITIVE_WHEN_GRANTED|USER_SENSITIVE_WHEN_DENIED`) são iguais às iniciais;
  - a permissão interna `com.vultus.demo.DYNAMIC_RECEIVER_NOT_EXPORTED_PERMISSION`, gerada pelo AndroidX, é distinta de `CAMERA` e não foi alterada.
- **Detecção contínua preservada:** 30 + 300 amostras, `p50/p95/p99 = 3.87 / 5.29 / 6.54 ms`, `FPS proc. = 23.9`, `480x432`, `Erros / Descartes = 0 / 0` (T09c: `3.80 / 5.75 / 9.22 ms`, `29.3`). Os números vêm de execução virtualizada e não representam aparelho.
- **Privacidade no logcat:** filtrado pelo PID do app, não há linhas com caixa, score, embedding, digest, token ou fixture. As 2 correspondências textuais são variáveis do sistema `GraphicsEnvironment` (`angle_gl_driver_selection_*`).

- **Smoke de regressão após R1/R2** (mesmo AVD sintético; `install -r` preservando `firstInstallTime` e o modelo; sem revogação e sem pacote de teste):
  - modo automático → "Ajuste necessário / Posicione o rosto na moldura / Tempo restante: 10 s", com câmera ativa;
  - Parar → "Captura interrompida / Captura parada pelo usuário", câmera liberada, e o estado continua "interrompida" 20 s depois (sem sobrescrita pelo ticker e sem retomada);
  - sessão deixada até o prazo → "Tempo esgotado" e câmera liberada;
  - detecção contínua inicia e para normalmente;
  - buffer de crash vazio, logcat do PID do app sem dados biométricos, `CAMERA` inalterada.

| Camada | Resultado | Limite |
|---|---|---|
| Host Rust | 7/7 da ponte | Sem JVM |
| JVM/JNI host | `AUTO_CAPTURE_JNI_OK` com BlazeFace e fixtures reais | `.so` do host (macOS) |
| Emulador sintético | Smoke de UI e ciclo de vida, sem rosto | A cena sintética não contém rosto |
| Emulador instrumentado | `OK (2 tests)` com fixture externa e `.so` ARM64 | Frames injetados, não CameraX |
| Webcam | **Não executado** | Não autorizado nesta tarefa |
| Aparelho físico | **Pendente (T09b)** | — |

---

## 3. Mutações em cópia descartável

Script reproduzível `/tmp/vultus-t16-mutations.sh`. Cada cópia é feita por `rsync` do checkout sem `.git`, `target`, `build` e `ios`, mais o AAR atual, e é apagada no fim.

| Mutação | Teste que falha |
|---|---|
| M1 ponte: `complete_processing` usa a seleção mais recente em vez do token recebido | Rust `stale_foreign_repeated_and_closed_tokens_never_consume_the_current_selection` (exit 101); JNI `late success of A after B` (exit 1) |
| M2 heurística: limite mínimo de largura `<` → `<=` | `FramingHeuristicTest` "width ratio limits are inclusive…" e "edge margin is inclusive…" (exit 1) |
| M3 hook: frame fechado antes do `onAnalyzed` | `AutoCaptureCoordinatorTest` "consumer must run before the frame is closed" e "hook only runs…"; JNI `empty frame closed exactly once` |
| M4 (R1): bind prossegue após falha de `start` | `AutoCaptureBindingTest` "failed automatic start never binds the camera…" (exit 1) |
| M5 (R2): renderizar o snapshot enfileirado em vez do estado vigente | `AutoCaptureBindingTest` "delayed analysis and ticker updates never overwrite…" (`[GUIDING, INTERRUPTED]` em vez de `[INTERRUPTED]`) e "publisher coalesces…" (exit 1) |
| M6 (R1): bind que falha mantém a sessão automática aberta | `AutoCaptureBindingTest` "failed bind closes the automatic session…" ("native session closed once expected 1 but was 0") |

A versão íntegra passou nos três conjuntos após as mutações.

---

## 4. Artefatos e higiene

- **AAR:** sem pesos nem fixtures. Os 8 símbolos `nativeAutoCapture*` estão em `.dynsym` arm64-v8a e armeabi-v7a.
- **APK da demo:** apenas `uses-permission android.permission.CAMERA` (mais a permissão interna do AndroidX citada acima), `assets/blaze_face_short_range.onnx` provisionado e nenhum `.jpg` ou fixture. Não há `uses-library` no app.
- **APK de teste:** só ele declara `android.test.runner` e o runner `android.test.InstrumentationTestRunner`. Não há dependência Maven nova (`useLibrary`).
- **Lint:** nenhum aviso novo nos arquivos da T16. Os avisos atuais (versões de dependências, ícone, `dataExtractionRules`, `btn_notices` não usado, `SetTextI18n` em `totalAccepted`) já existiam.

## 5. Limitações e pendências

- A heurística é geométrica e experimental. Ela não mede qualidade facial, nitidez, iluminação, olhos, pose, reflexo nem vivacidade. A pontuação de enquadramento não deve ser reutilizada como `QualityAssessment` de produto.
- O consumidor da demo só prova que o buffer selecionado é o frame analisado. Encaminhamento a cadastro ou 1:1 continua fora do escopo, assim como autenticação e PAD.
- Os limites do coordenador (20 s, 3 tentativas, corte 0,30) são da demo.
- Webcam e aparelho físico não foram exercitados. Latências do emulador não representam hardware.
- `LiveCounts` é diagnóstico de teste exposto pelo SDK (`liveNativeCounts`), sem dados de captura.
