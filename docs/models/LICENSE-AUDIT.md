# Auditoria de Licenças — Modelos, Pesos, Datasets e Runtimes (Vultus)

**Data da pesquisa:** 2026-12-15  
**Catálogo estruturado:** [`models/registry.toml`](../../models/registry.toml)  
**Esquema e regras de derivação:** [`docs/models/README.md`](./README.md)

> **Aviso de escopo:** Esta auditoria consolida evidências primárias públicas (arquivos `LICENSE`, *model cards* oficiais, páginas de datasets e artigos dos autores). Ela não constitui parecer jurídico e identifica objetivamente as questões que dependem de validação legal antes de distribuição comercial.

---

## 1. Método e regras de classificação

### Método aplicado
1. Coleta de fontes primárias por candidato, separando estritamente **código**, **pesos** e **dados de treino** (conforme `BRIEF.md` §2.3 e `plan-revised.md` P1).
2. Registro de evidências com `url`, `accessed` (`2026-12-15`), `quote` literal (≤ 300 caracteres) e `location` para PDFs/páginas dinâmicas.
3. Nenhum peso binário foi baixado para o repositório; tamanhos foram consultados apenas por cabeçalhos HTTP (`HEAD`), APIs de metadados ou documentação oficial.
4. Para modelos `green`, exigiu-se evidência direta no domínio/organização do titular para licença dos pesos, dados de treino, `commercial_use` e `consent_documented`.

### Tabela de classificação (`BRIEF.md` §4)

| Classe | Regra |
|---|---|
| `green` | Código **e** pesos com licença que permite uso comercial e redistribuição em app (ex.: MIT, Apache-2.0, BSD); dados de treino com proveniência documentada e sem termos que restrinjam uso comercial do modelo derivado. |
| `yellow` | Código e pesos permissivos, **mas** dados de treino com termos não comerciais, retirados de circulação (ex.: MS-Celeb-1M), sem consentimento documentado ou desconhecidos. Exige parecer jurídico antes de distribuir. |
| `red` | Código **ou** pesos com termos não comerciais, apenas pesquisa, sem licença (todos os direitos reservados), copyleft forte incompatível com distribuição proprietária embutida (GPL/AGPL nos pesos ou no código que seria embarcado), ou licença que exige termos comerciais pagos não negociados. |
| `unknown` | Faltam informações para aplicar as regras acima (inclui licenças da lista `REVIEW` como `custom`). |

A classe final de cada modelo é **derivada** automaticamente pelo pior fator segundo as regras determinísticas em [`docs/models/README.md`](./README.md#3-regra-de-derivação-determinística-de-classification).

---

## 2. Tabela-resumo por grupo

### 2.1 Detecção facial (`detection` — 7 candidatos)

| ID | Nome | Código | Pesos | Dados de treino | Classe | Tamanho (MB) | `mobile_fit` |
|---|---|---|---|---|---|---:|---|
| `blazeface-short-range` | MediaPipe BlazeFace (Short-Range) | Apache-2.0 | Apache-2.0 | `google-ar-consented-faces` | **`green`** | 0.23 | `good` |
| `blazeface-full-range` | MediaPipe BlazeFace (Full-Range) | Apache-2.0 | Apache-2.0 | `google-ar-consented-faces` | **`green`** | 1.08 | `good` |
| `yunet-2023mar` | YuNet (2023mar) | Apache-2.0 | MIT | `widerface` | `yellow` | 0.23 | `good` |
| `ultraface-slim-320` | Ultra-Light-Fast-Generic-Face-Detector-1MB | MIT | MIT | `widerface` | `yellow` | 1.20 | `good` |
| `openvino-face-detection-0200` | OpenVINO face-detection-0200 | Apache-2.0 | Apache-2.0 | `widerface` | `yellow` | 3.63 | `possible` |
| `insightface-scrfd-500m` | InsightFace SCRFD-500MF | MIT | `non-commercial` | `widerface` | `red` | unknown | `good` |
| `insightface-retinaface-mnet025` | InsightFace RetinaFace MobileNet-0.25 | MIT | `non-commercial` | `widerface` | `red` | unknown | `good` |

### 2.2 Reconhecimento facial (`recognition` — 7 candidatos)

| ID | Nome | Código | Pesos | Dados de treino | Classe | Tamanho (MB) | `mobile_fit` |
|---|---|---|---|---|---|---:|---|
| `insightface-arcface-w600k-r50` | InsightFace `buffalo_l` (R50@WebFace600K) | MIT | `non-commercial` | `webface600k` | `red` | 174.38 | `poor` |
| `insightface-arcface-w600k-mbf` | InsightFace `buffalo_sc` (MBF@WebFace600K) | MIT | `non-commercial` | `webface600k` | `red` | unknown | `good` |
| `adaface-ir18-webface4m` | AdaFace IR-18 (WebFace4M) | MIT | `commercial-required` | `webface4m` | `red` | unknown | `possible` |
| `edgeface-xs-gamma-06` | EdgeFace-XS (gamma=0.6) | BSD-3-Clause | CC-BY-NC-SA-4.0 | `webface260m` | `red` | 7.17 | `good` |
| `sface-2021dec` | OpenCV Zoo SFace (MobileFaceNet) | Apache-2.0 | Apache-2.0 | `[]` (não especificado) | `yellow` | 38.70 | `possible` |
| `facenet-inception-resnet-v1` | FaceNet-PyTorch InceptionResnetV1 | MIT | MIT | `vggface2` | `yellow` | unknown | `poor` |
| `vec2face-hsface200k` | Vec2Face FR ResNet (HSFace200K) | MIT | MIT | `hsface-synthetic` | `yellow` | 174.85 | `poor` |

### 2.3 Qualidade facial (`quality` — 6 candidatos)

| ID | Nome | Código | Pesos | Dados de treino | Classe | Tamanho (MB) | `mobile_fit` |
|---|---|---|---|---|---|---:|---|
| `ofiq-iso-29794-5` | OFIQ (ISO/IEC 29794-5 Reference) | MIT | `custom` | `[]` (múltiplos submodelos ISO) | `unknown` | unknown | `possible` |
| `ediffiqa-tiny-2024jun` | OpenCV Zoo eDifFIQA(T) | CC-BY-4.0 | CC-BY-4.0 | `vggface2` | `yellow` | 7.27 | `good` |
| `magface-iresnet50` | MagFace (iResNet50) | Apache-2.0 | Apache-2.0 | `ms1mv2` | `yellow` | unknown | `poor` |
| `sdd-fiqa` | SDD-FIQA | Apache-2.0 | Apache-2.0 | `ms1mv2` | `yellow` | unknown | `possible` |
| `ser-fiq` | SER-FIQ (on ArcFace) | CC-BY-NC-SA-4.0 | `non-commercial` | `ms1mv2` | `red` | unknown | `poor` |
| `cr-fiqa` | CR-FIQA(S) | CC-BY-NC-4.0 | CC-BY-NC-4.0 | `ms1mv2` | `red` | unknown | `poor` |

### 2.4 Detecção de ataques de apresentação / PAD passivo (`pad` — 5 candidatos)

| ID | Nome | Código | Pesos | Dados de treino | Classe | Tamanho (MB) | `mobile_fit` |
|---|---|---|---|---|---|---:|---|
| `silent-face-minifasnet-v2` | Silent-Face-Anti-Spoofing (MiniFASNetV2) | Apache-2.0 | Apache-2.0 | `[]` (não documentado) | `yellow` | 1.85 | `good` |
| `faceplugin-liveness-mobilenetv2` | Faceplugin Liveness (MobileNetV2) | MIT-0 | MIT-0 | `[]` (não documentado) | `yellow` | 32.11 | `possible` |
| `feathernets-b` | FeatherNets (FeatherNetB) | Apache-2.0 | Apache-2.0 | `casia-surf` | `yellow` | unknown | `good` |
| `celeba-spoof-resnet18` | CelebA-Spoof ResNet-18 (INT8) | MIT | `non-commercial` | `celeba-spoof` | `red` | 11.00 | `possible` |
| `cdcn-pp` | CDCN / CDCN++ | `research-only` | `research-only` | `oulu-npu` | `red` | unknown | `poor` |

### 2.5 Landmarks, estado ocular e pose (`landmarks` / `eye_state` / `head_pose` — 6 candidatos)

| ID | Tarefa | Nome | Código | Pesos | Dados de treino | Classe | Tamanho (MB) | `mobile_fit` |
|---|---|---|---|---|---|---|---:|---|
| `mediapipe-face-landmarker` | `landmarks` (+ `eye_state` blendshapes) | MediaPipe Face Landmarker | Apache-2.0 | Apache-2.0 | `google-facemesh-ar-faces` | `yellow` | 3.76 | `good` |
| `rtmpose-face-wflw` | `landmarks` | RTMPose-Face (WFLW) | Apache-2.0 | Apache-2.0 | `wflw` | `yellow` | 33.60 | `possible` |
| `pfld-106` | `landmarks` | PFLD-pytorch (98/106) | `none` | `none` | `wflw` | `red` | unknown | `good` |
| `insightface-2d106det` | `landmarks` | InsightFace 2d106det | MIT | `non-commercial` | `[]` | `red` | 5.00 | `good` |
| `6drepnet` | `head_pose` | 6DRepNet | MIT | MIT | `300w-lp` | `yellow` | unknown | `possible` |
| `whenet` | `head_pose` | WHENet | BSD-3-Clause | BSD-3-Clause | `300w-lp`, `cmu-panoptic` | `yellow` | 18.02 | `possible` |

---

## 3. Shortlist para o benchmark da T05

Apenas modelos classificados como **`green`** entram diretamente na shortlist comercial sem bloqueio jurídico prévio.

| Grupo | Candidatos `green` (até 2) | Justificativa / Situação |
|---|---|---|
| `detection` | 1. `blazeface-short-range` (0.23 MB)<br>2. `blazeface-full-range` (1.08 MB) | Ambos têm código e pesos `Apache-2.0` do Google, tamanho compatível com o orçamento de 30 MB, latência de ~2.94 ms CPU / 7.41 ms GPU (Pixel 6, Short-Range) e Model Cards oficiais declarando treinamento em imagens consentidas com avaliação de viés por 17 sub-regiões, gênero e tons de pele. *(Pendente apenas confirmação jurídica das 2 perguntas em `legal_questions`.)* |
| `recognition` | **Nenhum candidato `green`** | Todos os pesos públicos auditados apresentam bloqueio nos pesos (`InsightFace`, `AdaFace`, `EdgeFace` = `red`) ou nos dados de treino (`SFace`, `FaceNet`, `Vec2Face/HSFace` = `yellow`). |
| `quality` | **Nenhum candidato `green`** | Modelos neurais auditados dependem de `MS1MV2` ou `VGGFace2` (ambos `withdrawn = true`) ou usam licenças `CC-BY-NC*`; o `OFIQ` (MIT no código C++) possui modelos externos com licenças mistas no portal ISO (`unknown`). |
| `pad` | **Nenhum candidato `green`** | Nenhum modelo passivo aberto auditado possui licença permissiva combinada com proveniência comercial e consentida dos dados de treino (`Silent-Face` e `Faceplugin` não documentam os dados; `FeatherNets`, `CelebA-Spoof`, `CDCN` usam datasets acadêmicos/restritos). |
| `landmarks` / `eye_state` / `head_pose` | **Nenhum candidato `green`** | `mediapipe-face-landmarker` (3.76 MB, Apache-2.0, cobre landmarks + blendshapes `eyeBlinkLeft`/`Right`) ficou em `yellow` estritamente porque os PDFs de Face Mesh V2 e Blendshape V2 não contêm a declaração textual de consentimento presente nos PDFs do BlazeFace; `6DRepNet`, `WHENet` e `RTMPose` usam `300W-LP`/`WFLW`. |

### Saídas possíveis para os grupos sem candidato `green` (decisão de produto/jurídica, fora do escopo da T03)

1. **`recognition`:**
   - **Licença comercial de fornecedor:** negociar licença comercial para arquiteturas compactas já avaliadas (ex.: `EdgeFace-XS` com o Idiap Research Institute, ou `AdaFace` com a MSU Technologies).
   - **Treino próprio com dados próprios ou sintéticos auditados:** treinar uma arquitetura aberta leve (ex.: MobileFaceNet/EdgeFace `BSD-3-Clause`) usando coleta própria consentida ou dados sintéticos cuja geração não dependa de datasets não comerciais (ou validar juridicamente o uso de `HSFace`/`Vec2Face`).
   - **Adiar a capacidade:** no PoC técnico interno, validar o pipeline de inferência/alinhamento com modelo de avaliação sem distribuir pesos em produto até a definição jurídica.
2. **`quality`:**
   - **Subconjunto algorítmico / clássico do OFIQ + heurísticas:** usar métricas determinísticas ISO/IEC 29794-5 sem redes neurais restritas (nitidez, luminância, contraste, pose geométrica a partir de landmarks) sob código MIT/próprio.
   - **Treino próprio:** treinar um regressor leve de qualidade com dados próprios/sintéticos consentidos, evitando `MS1MV2` e `VGGFace2`.
   - **Auditoria do pacote ISO do OFIQ / licença comercial / adiar qualidade neural:** verificar quais submodelos específicos do `OFIQ-MODELS.zip` têm licença comercial permissiva.
3. **`pad`:**
   - **Licença comercial de fornecedor:** contratar SDK/modelo comercial de PAD passivo (preferencialmente com avaliação ISO/IEC 30107-3).
   - **Treino próprio com dados próprios/sintéticos:** treinar uma arquitetura permissiva leve (ex.: MiniFASNetV2 `Apache-2.0` ou FeatherNetB `Apache-2.0`) exclusivamente sobre capturas próprias consentidas de ataques (papel impresso, tela, replay) e amostras genuínas.
   - **Adiar PAD passivo / priorizar desafios ativos:** iniciar o PoC sem embarcar pesos de PAD passivo de terceiros, apoiando-se em desafios ativos e sinais do pipeline até aquisição/treino de modelo próprio.
4. **`landmarks` / `eye_state` / `head_pose`:**
   - **Parecer jurídico / esclarecimento junto ao Google:** validar se a declaração Apache-2.0 do MediaPipe Face Landmarker sem texto explícito de consentimento no PDF atende ao apetite de risco, ou obter confirmação de proveniência do titular.
   - **Heurística geométrica sobre os 6 keypoints `green` do BlazeFace + treino próprio:** para detecção de pose básica/centralização no PoC, usar os 6 keypoints já fornecidos pelo `blazeface-short-range` (`green`), ou treinar um regressor leve de landmarks/blink (`PFLD`/`MobileNet`) em dados próprios/consentidos.
   - **Adiar desafios ativos avançados:** limitar o PoC aos controles possíveis com detecção `green` até decisão sobre landmarks.

---

## 4. Riscos e achados principais

1. **Armadilha de "repositório MIT/Apache com pesos não comerciais":** Casos emblemáticos como `deepinsight/insightface` (código MIT, pesos `non-commercial`), `mk-minchul/AdaFace` (código MIT, pesos exigem licença comercial MSU) e `otroshi/edgeface` (código `BSD-3-Clause`, pesos `CC-BY-NC-SA-4.0`) provam que confiar apenas na badge de licença do GitHub levaria à violação imediata de licença em produção.
2. **Contaminação generalizada por datasets retirados ou não comerciais:** Quase todo o ecossistema público de reconhecimento (`WebFace600K`, `WebFace4M`, `WebFace260M`, `VGGFace2`) e qualidade (`MS1MV2`, `VGGFace2`) deriva de raspagem da web sem consentimento ou foi explicitamente retirado pelos autores (`MS-Celeb-1M` pela Microsoft em 2019; `VGGFace2` por Oxford; `IJB-A/B/C` pelo NIST em 2023). Até modelos com pesos MIT/Apache (`YuNet`, `UltraFace`, `eDifFIQA(T)`, `MagFace`) herdam esse risco via dados de treino (`WIDER FACE` em `CC-BY-NC-ND`, `VGGFace2`, `MS1MV2`).
3. **Escassez crítica de PAD passivo comercialmente utilizável:** Nenhum modelo aberto de anti-spoofing auditado trouxe combinação de licença permissiva + dataset comercial consentido documentado (`Silent-Face` e `Faceplugin` omitem os dados de treino; `CelebA-Spoof` e `OULU-NPU` proíbem uso comercial; `CDCN` restringe a pesquisa).
4. **Risco de contaminação indireta em dados sintéticos:** Mesmo no `Vec2Face/HSFace` (código, pesos e dataset sintético em MIT), o gerador foi treinado em `WebFace4M` e houve correção de *identity leakage* em 2025-04-15, exigindo cautela antes de considerá-lo livre de ônus.
5. **Orçamento de tamanho (30 MB):** Modelos baseados em ResNet50/100 (`buffalo_l` 174 MB, `Vec2Face` 174 MB) ou RTMPose (33.6 MB) extrapolam o orçamento total do SDK no `plan.md` §12 (`30 MB`), reforçando a necessidade de arquiteturas estilo BlazeFace (0.23 MB), MiniFASNetV2 (1.85 MB) e backbones compactos (~1–7 MB) quando houver modelo licenciado.

---

## 5. Datasets de avaliação utilizáveis e limites

Atendendo a `plan-revised.md` L2 (avaliação por grupo demográfico, além de verificação, PAD e qualidade):

| ID | Tipo | Licença | Uso no projeto | Publicação de resultados / Limites |
|---|---|---|---|---|
| `fairface` | Demografia (raça, gênero, idade) | `CC-BY-4.0` | `eval` | Uso e publicação de resultados permitidos com atribuição (`CC BY 4.0`). Imagens originadas do YFCC-100M sem consentimento biométrico específico; usar apenas para **avaliação interna de fairness**, nunca para treino comercial. |
| `rfw` | Demografia / Verificação 1:1 | `non-commercial` | `eval` | Apenas pesquisa não comercial mediante solicitação por e-mail institucional; redistribuição de imagens proibida; verificar com jurídico se publicação externa de métricas agregadas do SDK comercial fere a cláusula não comercial. |
| `lfw` | Verificação 1:1 | `none` | `eval` | Baseline histórico sem licença formal; apenas benchmark interno de referência, sem redistribuição de imagens (página original UMass indisponível). |
| `xqlfw` | Qualidade / Cross-resolution | `MIT` (código/protocolo) | `eval` | Código MIT; imagens derivadas do LFW degradadas sinteticamente; apenas avaliação interna de FIQA. |
| `ofiq-conformance` | Qualidade (ISO/IEC 29794-5) | `custom` (portal ISO) | `eval` | Conjunto de 28+ imagens de conformidade do portal ISO (`OFIQ-IMAGES.zip`); verificar termos específicos dentro do arquivo baixado antes de publicar imagens ou redistribuir. |
| `celeba-spoof` | PAD passivo | `non-commercial` | `eval` | Estritamente não comercial; proíbe copiar, redistribuir ou explorar comercialmente imagens/dados derivados. Usar só em benchmark interno de P&D não comercial. |
| `casia-surf` | PAD passivo (RGB/Depth/IR) | `unknown` | `eval` | Benchmark acadêmico ChaLearn (1.000 sujeitos); página oficial e arXiv não explicitam licença. Uso restrito a avaliação interna. |
| `oulu-npu` | PAD passivo móvel | `custom` (EULA institucional) | `eval` | Requer EULA assinado por pesquisador com posição permanente no instituto e e-mail institucional; proibido uso comercial. |
| `widerface` | Detecção facial | `CC-BY-NC-ND` | `eval` | Apenas avaliação interna; proibido uso comercial e distribuição de derivados. |
| `ijb-c` | Verificação 1:1 | `withdrawn` | `none` | **Não utilizar:** distribuição oficialmente encerrada pelo NIST em 2023-03-14. |

> **Nota sobre benchmark externo e alegações públicas:** Como quase todos os datasets públicos de avaliação (`RFW`, `CelebA-Spoof`, `WIDER FACE`, `OULU-NPU`, `LFW`) possuem restrições não comerciais ou ausência de licença, recomenda-se manter os testes nesses conjuntos como **avaliação interna de laboratório** e, para métricas publicadas em materiais comerciais (conforme `plan.md` §12 e §17.7), construir um **conjunto próprio de avaliação consentido e balanceado para o perfil demográfico brasileiro**, complementado por `FairFace` (`CC-BY-4.0`, com ressalva jurídica sobre coleta original).

---

## 6. Perguntas consolidadas para o advogado

1. **Datasets proprietários com declaração pública de consentimento (`MediaPipe BlazeFace`):** A declaração no Model Card oficial do Google (*"trained and evaluated on consented images of people using a mobile AR application"*) aliada à licença `Apache-2.0` dos pesos é suficiente sob a LGPD para distribuição comercial embutida, mesmo sem acesso aos termos de consentimento originais do Google?
2. **Cláusulas *Out-of-Scope Applications* em Model Cards (`BlazeFace`, `FaceMesh`):** A nota *"Any form of surveillance or identity recognition is explicitly out of scope"* no PDF do Model Card cria alguma limitação contratual quando os pesos são licenciados sob `Apache-2.0` e o modelo atua apenas na detecção facial (não na identificação)?
3. **Ausência de menção explícita a consentimento (`MediaPipe Face Landmarker`):** Os PDFs de `Face Mesh V2` e `Blendshape V2` têm `Apache-2.0`, mas omitem a frase sobre imagens consentidas presente no BlazeFace. Esse risco impede uso comercial sem confirmação adicional do Google?
4. **Pesos permissivos (`MIT` / `Apache-2.0` / `CC-BY-4.0`) treinados em datasets não comerciais (`WIDER FACE` `CC-BY-NC-ND`, `CASIA-SURF`, `300W-LP`, `WFLW`):** Na visão jurídica aplicável (Brasil/EUA), a restrição não comercial ou *No-Derivatives* (`NC-ND`) do dataset de treino se propaga aos pesos neurais já treinados quando o autor do modelo os publica sob `MIT` ou `Apache-2.0`?
5. **Pesos permissivos treinados em datasets retirados por privacidade (`VGGFace2`, `MS1MV2`):** Qual o nível de passivo LGPD e contratual ao embarcar modelos `CC-BY-4.0`/`Apache-2.0`/`MIT` (`eDifFIQA(T)`, `FaceNet`, `MagFace`, `SDD-FIQA`) cujo treino utilizou datasets posteriormente retirados por questões de consentimento?
6. **Pesos permissivos sem documentação dos dados de treino (`Silent-Face-Anti-Spoofing`, `Faceplugin`, `SFace`):** É aceitável distribuir comercialmente pesos `Apache-2.0` ou `MIT-0` cuja origem dos dados de treino é opaca/não declarada?
7. **Dados sintéticos derivados de gerador treinado em dataset não comercial (`Vec2Face / HSFace`):** O dataset sintético `HSFace` e seus pesos estão sob `MIT`, mas o gerador foi treinado no `WebFace4M` e houve correção de *identity leakage* em 2025-04-15. Existe contaminação jurídica ou risco de dados pessoais residuais?
8. **Auditoria de submodelos do pacote ISO do `OFIQ`:** Quais submodelos de `OFIQ-MODELS.zip` (além dos módulos C++ algorítmicos `MIT`) possuem termos compatíveis com distribuição comercial embarcada?
9. **Avaliação interna vs. publicação de métricas em datasets não comerciais:** Avaliar o SDK comercial internamente contra datasets não comerciais (`RFW`, `WIDER FACE`, `CelebA-Spoof`) e publicar apenas métricas agregadas (FAR/FRR/APCER) viola cláusulas `non-commercial`?

---

## 7. Notas sobre runtimes e aceleração mobile

| Runtime | Licença | Plataformas | Aceleradores documentados | Observações para o core Rust (Vultus) |
|---|---|---|---|---|
| **ONNX Runtime** (`onnxruntime`) | `MIT` | Android, iOS, Linux, macOS, Windows | CPU, `XNNPACK`, `NNAPI` *(descontinuado)*, `CoreML`, `QNN` | Maturidade alta e bindings Rust (`ort`). **NNAPI foi descontinuado a partir do Android 15 (API 35)** segundo a documentação oficial do Android NDK; priorizar `XNNPACK` (CPU) e `QNN` (Qualcomm NPU) com fallback CPU no Android, e `CoreML` no iOS. |
| **LiteRT** (`litert`, ex-TFLite) | `Apache-2.0` | Android, iOS, Linux, macOS, Windows, Web | CPU, `XNNPACK`, GPU (`ML Drift`: OpenCL/OpenGL/Metal), `CoreML`, `QNN`, NPU (`Compiled Model API`) | Runtime nativo dos modelos MediaPipe (`BlazeFace`, `Face Landmarker`). A nova *Compiled Model API* substitui os delegates legados e o NNAPI descontinuado, unificando GPU e NPUs de múltiplos fabricantes (Qualcomm, Tensor, MediaTek). |
| **Sonos tract** (`tract`) | `Apache-2.0 OR MIT` | Android, iOS, Linux, macOS, Windows, Wasm | CPU NEON/SIMD, Metal / Apple GPU | 100% Rust puro (zero FFI C++), empacotamento mínimo e previsível no core Rust para Android/iOS; executa ONNX/NNEF em CPU NEON, mas tem cobertura limitada de NPUs Android em comparação a ORT/LiteRT. |
| **Tencent ncnn** (`ncnn`) | `BSD-3-Clause` *(+ componentes Zlib)* | Android, iOS, Linux, macOS, Windows, Wasm | CPU NEON, Vulkan GPU | Muito compacto e sem dependências externas em runtime, excelente em CPU ARM e Vulkan GPU; exige conversão de modelos para `.param`/`.bin` via `pnnx`/`onnx2ncnn` e FFI C++. |
| **MediaPipe Tasks Vision** (`mediapipe-tasks`) | `Apache-2.0` | Android, iOS, Linux, macOS, Windows, Web | CPU, `XNNPACK`, GPU OpenGL/Metal | Útil como referência de pré/pós-processamento (NMS/anchors do BlazeFace e pipeline do Face Landmarker) ou integração nativa por plataforma sobre LiteRT. |
| **Hugging Face candle** (`candle`) | `Apache-2.0 OR MIT` | Android, iOS, Linux, macOS, Windows, Wasm | CPU, Metal, CUDA | Opção secundária 100% Rust para modelos leves em CPU/Metal, porém sem suporte maduro a aceleração GPU/NPU Android. |

### Alerta crítico de plataforma (Android 15 — `plan-revised.md` L4)
- A documentação oficial do Android NDK confirma expressamente que **o NNAPI foi descontinuado no Android 15** (*"was deprecated in Android 15"*), recomendando migração para CPU (`XNNPACK`) ou runtime GPU/NPU nativo (ex.: LiteRT GPU/ML Drift ou QNN/vendor NPU). Portanto, a arquitetura da T05 não deve depender de NNAPI como acelerador principal no Android.
