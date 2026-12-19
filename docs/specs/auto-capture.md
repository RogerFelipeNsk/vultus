# Captura automática no core Rust

`vultus_core::auto_capture` coordena observações já calculadas pelo consumidor. Não lê frames,
executa detector/avaliador, infere causas de qualidade, autentica, valida liveness, cria cadastro ou
persiste dados. A seleção indica somente que o frame corrente pode ser encaminhado ao próximo
estágio do fluxo.

## Exemplo mínimo

O mesmo exemplo é compilado e executado como doctest do módulo `vultus_core::auto_capture`.

```rust
use vultus_core::auto_capture::{AutoCaptureSession, CaptureObservation, FrameSelection};
use vultus_core::capture::{CaptureConfig, CaptureState};
use vultus_core::signals::{QualityAssessment, QualityGate, Score, SignalOrigin};

let gate = QualityGate::new(Score::new(0.8)?);
let mut capture = AutoCaptureSession::new(CaptureConfig::new(3, 30_000)?, gate, 0);
let assessment = QualityAssessment::new(Score::new(0.82)?, vec![], SignalOrigin::Heuristic);
let update = capture.observe(CaptureObservation::SingleFace(assessment), 1)?;
for event in update.events() {
    // Encaminhe estado/orientação ao seu observador headless ou UI.
    let _ = event;
}
let FrameSelection::SelectedForProcessing(selection_id) = update.selection().clone() else {
    panic!("quality gate should select this frame");
};
// Envie o frame corrente ao estágio seguinte e reporte o resultado dessa seleção pelo id.
capture.complete_processing(&selection_id, 2)?;
assert_eq!(*capture.state(), CaptureState::Captured);
# Ok::<(), vultus_core::error::Error>(())
```

## Contrato de entrada e eventos

- `CaptureObservation::NoFace` e `MultipleFaces` registram as observações calculadas pelo
  pipeline integrador. `SingleFace` exige `QualityAssessment`; a API não aceita um `bool` de
  aprovação.
- A decisão é `QualityGate::is_satisfied`: score maior ou igual ao corte configurado e nenhuma
  `CaptureIssue`. Score abaixo do corte sem issue recebido produz orientação
  `QualityBelowThreshold` / `QUALITY_BELOW_THRESHOLD`; isso descreve o resultado do gate e não
  afirma que o core detectou a causa da baixa qualidade. O integrador pode orientar a melhorar a
  qualidade geral da imagem e tentar novamente.
- `CaptureUpdate::events()` conserva a ordem de emissão. Mudanças de feedback emitem
  `IssuesUpdated`; transições emitem `StateChanged`; timeout emite `StateChanged` seguido de
  `SessionEnded`. Feedback repetido idêntico não gera duplicata; quando a lista muda, a lista
  completa substitui a anterior, inclusive `[]` para limpar a orientação. Exemplo: após
  `QUALITY_BELOW_THRESHOLD`, uma observação `NoFace` emite `IssuesUpdated([FACE_OUT_OF_FRAME])` e o
  motivo de baixa qualidade deixa de estar ativo.
- `SelectedForProcessing(SelectionId)` vale apenas para o frame fornecido naquela chamada. O id é
  opaco, crescente dentro da sessão e não contém dado biométrico. Ele só é válido na sessão que o
emitiu; o id de outra sessão é rejeitado mesmo com a mesma sequência. O core não guarda imagem nem
  score em eventos. A seleção automática deixa a sessão em `Ready`; o consumidor passa o frame
  corrente ao estágio seguinte sem pedir confirmação manual e devolve o mesmo id ao concluir ou
  reportar falha.
- Enquanto a seleção estiver pendente, observações posteriores são ignoradas sem evento nem nova
  seleção; elas não substituem o frame nem removem `Ready`. A conclusão ou falha com id obsoleto,
  repetido ou pertencente à seleção anterior retorna `InvalidCaptureState` sem consumir a tentativa
  pendente atual. Timeout ainda é verificado antes dessa validação e invalida a seleção pendente:
uma resposta recebida no instante exato do deadline encerra a sessão com `StateChanged` e um único
`SessionEnded { TimedOut }` sem consumir tentativa; qualquer resposta posterior, inclusive repetida,
retorna `InvalidCaptureState` sem novo evento terminal. `Captured`, `TimedOut` e
`AttemptsExhausted` nunca são reabertos.
- O fluxo pode encaminhar a seleção ao processamento de enrollment ou de verificação 1:1. O
  encerramento da captura não produz `Decision`, autenticação, prova de liveness, template ou
  persistência; permanecem aplicáveis os gates já existentes desses fluxos.

## Estados, relógio e tentativas

O estado começa em `Idle`, muda para `Guiding(issues)` diante de observação que não passa e para
`Ready` quando uma face única satisfaz o gate e registra um único `SelectionId` pendente. A API
reutiliza `CaptureConfig` para tentativas e
timeout; não define limiar de score nem substitui a política de risco do integrador.

Todos os timestamps são nanosegundos monotônicos fornecidos pelo chamador, na mesma origem usada
em `started_at_ns`. O prazo global é inclusivo: no instante exato ou depois do deadline, timeout é
avaliado antes da observação, mesmo se ela contiver score suficiente. `advance_time` aplica o mesmo
contrato sem frame. Regressão do relógio retorna `InvalidCaptureState` e não muda o estado da
sessão.

Frames em orientação não consomem tentativa. Uma tentativa só é consumida quando o consumidor
reporta o resultado do processamento de uma seleção: `complete_processing` registra conclusão da
captura, ou `record_processing_failure` registra falha e opcionalmente issues acionáveis já
calculadas pelo consumidor. O segundo caminho chama internamente o contrato existente com
`accepted = false`; nenhum método da API nova permite enviar `accepted = true` ou qualquer flag de
aprovação. Ao consumir a última tentativa frustrada, o estado termina em `AttemptsExhausted`.

## Lacunas de integração

O core recebe sinais tipados, mas não fornece detector, avaliador, pesos ou limiares de produto.
O adaptador Android precisa encaminhar observações, qualidade e timestamps monotônicos e usar o
frame selecionado enquanto ele ainda estiver disponível. A integração e instrumentação física
continuam pendentes (incluindo a pendência T09b); testes desta especificação executam offline no
host e não alegam cobertura de câmera ou aparelho.
