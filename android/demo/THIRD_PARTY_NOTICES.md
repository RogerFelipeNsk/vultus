# Avisos de Licença — Demo Android (`com.vultus.demo`)

Esta demonstração interna (`com.vultus.demo`) utiliza exclusivamente o detector facial pré-treinado aprovado abaixo, provisionado localmente fora do repositório Git e fora do `vultus-sdk-release.aar`, verificado por digest criptográfico SHA-256 antes do uso:

- **Modelo:** MediaPipe BlazeFace (Short-Range, `v1-2023-04-26`)
- **Artefato derivado:** `blaze_face_short_range.onnx` (`425 659 B`)
- **SHA-256 esperado:** `2d83bf713a7bf67b1d8d65b3d4eb297a4f1029bce51cf0d9f7723046648f10a7`
- **Licença do código e dos pesos:** Apache License, Version 2.0 (Google LLC / MediaPipe)
- **Origem:** <https://github.com/google-ai-edge/mediapipe>
- **Escopo de uso:** Apenas detecção facial local em memória na demo interna. Não realiza identificação 1:1, cadastro, extração de embeddings (`SFace` permanece fora deste fluxo), avaliação de qualidade, prova de vida (PAD) ou autenticação. Aplicações de vigilância ou reconhecimento de identidade estão explicitamente fora do escopo do Model Card oficial do BlazeFace.

```text
Copyright 2023 The MediaPipe Authors.

Licensed under the Apache License, Version 2.0 (the "License");
you may not use this file except in compliance with the License.
You may obtain a copy of the License at

    http://www.apache.org/licenses/LICENSE-2.0

Unless required by applicable law or agreed to in writing, software
distributed under the License is distributed on an "AS IS" BASIS,
WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
See the License for the specific language governing permissions and
limitations under the License.
```
