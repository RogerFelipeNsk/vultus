# Especificação do Pipeline de Frames: YUV, Orientação e Coordenadas (`vultus-core` / `vultus-infer`)

Este documento especifica o contrato de entrada de frames (`REQ-CAP-002`), a semântica de rotação e espelhamento, a conversão de cor BT.601 e o sistema de coordenadas das detecções biométricas do Vultus.

---

## 1. Contrato de planos e formatos (`vultus-core`)

Definido em [`crates/vultus-core/src/frame.rs`](../../crates/vultus-core/src/frame.rs) (API pública congelada em [`crates/vultus-core/api/public-api.txt`](../../crates/vultus-core/api/public-api.txt)):

| Formato (`PixelFormat`) | Variante (`FramePlanes`) | Layout de memória | Restrições de validação |
|---|---|---|---|
| `Rgb8` | `Packed { data, row_stride }` | `R, G, B` entrelaçado (3 B/px) | `width, height > 0`; `row_stride >= 3 * width` |
| `Bgra8` | `Packed { data, row_stride }` | `B, G, R, A` entrelaçado (4 B/px) | `width, height > 0`; `row_stride >= 4 * width` |
| `Nv21` | `SemiPlanar { y, y_stride, uv, uv_stride }` | Plano `Y` + plano `VU` entrelaçado (4:2:0) | `width, height` pares `>= 2`; `y_stride >= width`; `uv_stride >= width` |
| `Nv12` | `SemiPlanar { y, y_stride, uv, uv_stride }` | Plano `Y` + plano `UV` entrelaçado (4:2:0) | Idêntico a `Nv21` |
| `I420` | `Planar { y, y_stride, u, u_stride, v, v_stride }` | Três planos separados `Y`, `U`, `V` (`pixel_stride = 1`) | `width, height` pares `>= 2`; `y_stride >= width`; `u_stride, v_stride >= width / 2` |
| `Yuv420888` | `Yuv420 { y, y_stride, u, u_stride, u_pixel_stride, v, v_stride, v_pixel_stride }` | Genérico de 3 planos com `pixel_stride` de croma (`1` ou `2`) | `width, height` pares `>= 2`; `u_pixel_stride, v_pixel_stride ∈ {1, 2}`; span mínimo por linha |

### Regra de validação para `YUV_420_888` sem cópia (planos sobrepostos)

Conforme a documentação oficial do Android `ImageFormat.YUV_420_888` e `Image.Plane`, o plano `Y` tem sempre `pixelStride = 1`, enquanto `U` e `V` possuem subamostragem `cw = width / 2`, `ch = height / 2` e `pixelStride` igual a `1` (planar) ou `2` (entrelaçado no mesmo buffer físico).

Quando `U` e `V` compartilham um buffer `VU`/`UV` com `pixel_stride = 2` (por exemplo, `v` no offset `0` e `u` no offset `1`), o último elemento acessado na última linha do plano `U` ou `V` está no deslocamento `(ch - 1) * row_stride + (cw - 1) * pixel_stride`, ocupando `1` byte. Logo, o span mínimo de cada linha é:

```text
row_span = (cw - 1) * pixel_stride + 1
min_len  = (ch - 1) * row_stride + row_span
```

Exigir `row_stride >= row_span` e `plane.len() >= min_len` (com aritmética `checked_*`, sem overflow e sem panic) aceita diretamente os `ByteBuffer`s retornados pelo Android Camera2/CameraX sem cópia nem padding sintético no último byte.

---

## 2. Semântica de rotação, espelho e sistema de coordenadas

### 2.1 Significado de `mirrored` (cena real vs. preview)

Em biometria 1:1, o modelo de detecção e o modelo de embedding **nunca** devem receber um rosto espelhado: o template de cadastro e o template de verificação devem corresponder à **mesma cena real em pé**, independentemente de a interface mostrar um preview espelhado na câmera frontal.

- **`mirrored = true`** significa que **o conteúdo do buffer de entrada já está espelhado horizontalmente em relação à cena real em pé** — por exemplo, iOS `AVCaptureConnection.isVideoMirrored = true` na câmera frontal (conforme documentação oficial da Apple para `AVCaptureConnection`).
- **`mirrored = false`** significa que o conteúdo do buffer representa diretamente a cena real (após compensar a rotação do sensor). No Android CameraX (`ImageAnalysis.Analyzer`), os buffers `ImageProxy` entregam os pixels crus do sensor **sem** espelhamento mesmo na câmera frontal (apenas o `PreviewView` espelha a visualização; `imageInfo.rotationDegrees` informa exclusivamente a rotação horária para deixar o frame em pé). Portanto, o binding CameraX deve passar `mirrored = false`.

Os construtores existentes `FrameRef::from_planes` e `FrameRef::from_contiguous` preservam sua assinatura original e inicializam `mirrored = false` e `yuv_range = YuvRange::Full`; os métodos `with_mirrored`, `with_orientation` e `with_yuv_range` configuram os metadados explicitamente.

### 2.2 Ordem de normalização (buffer do sensor → cena real em pé)

Dado um buffer de sensor de dimensões `(W_s, H_s)`:

1. **Rotação horária (`Rotation`):** traz o frame do sensor para a orientação em pé `(W_u, H_u)`:
   - `Deg0`: `(W_u, H_u) = (W_s, H_s)`, `(rx, ry) = (sx, sy)`
   - `Deg90`: `(W_u, H_u) = (H_s, W_s)`, `(rx, ry) = (H_s - sy, sx)`
   - `Deg180`: `(W_u, H_u) = (W_s, H_s)`, `(rx, ry) = (W_s - sx, H_s - sy)`
   - `Deg270`: `(W_u, H_u) = (H_s, W_s)`, `(rx, ry) = (sy, W_s - sx)`
2. **Desespelhamento horizontal (se `mirrored == true`):** desfaz o espelho horizontal no espaço em pé para restaurar a cena real:
   - `(ux, uy) = (W_u - rx, ry)` (ou `(rx, ry)` se `mirrored == false`).

### 2.3 Sistema de coordenadas de saída e helper de UI

- **Saída das detecções (`BoundingBox` e os 6 `keypoints`):** sempre em pixels no sistema da **cena real em pé** (`[0, W_u] × [0, H_u]`, origem no canto superior esquerdo, `x` crescente para a direita, `y` crescente para baixo).
- **Preview espelhado na UI:** quando o aplicativo exibir um preview espelhado para o usuário (ex.: câmera frontal), a conversão de coordenadas da cena real em pé para o preview espelhado é feita fora da inferência pelas funções puras `display_mirrored_point(W_u, p)` (`x' = W_u - x`) e `display_mirrored_bbox(W_u, bbox)` (`x' = W_u - (x + width)`).

### 2.4 Exemplo numérico canônico

Seja um frame de sensor `640 × 480` (`W_s = 640, H_s = 480`), `Rotation::Deg90` e `mirrored = true` (`W_u = 480, H_u = 640`):

- **Ida (`sensor → cena real em pé`):** ponto `(sx, sy) = (100.0, 50.0)`
  1. Rotação 90° CW: `rx = 480.0 - 50.0 = 430.0`, `ry = 100.0`.
  2. Desfaz espelho horizontal: `ux = 480.0 - 430.0 = 50.0`, `uy = 100.0`.
- **Volta (`cena real em pé → sensor`):** ponto `(ux, uy) = (50.0, 100.0)`
  1. Reaplica espelho horizontal: `rx = 480.0 - 50.0 = 430.0`, `ry = 100.0`.
  2. Desfaz rotação 90° CW (90° CCW): `sx = ry = 100.0`, `sy = 480.0 - 430.0 = 50.0` (exato).
- **Preview UI espelhado (`display_mirrored_point`):** `(50.0, 100.0) → (480.0 - 50.0, 100.0) = (430.0, 100.0)`.

---

## 3. Conversão BT.601 e faixas de cor (`YuvRange`)

### 3.1 Faixa padrão e faixas suportadas

- **`YuvRange::Full` (padrão):** segue **JFIF / ITU-T T.871 §7** (`Y, U, V ∈ [0, 255]`, croma centrada em `128`), padrão utilizado pelas câmeras Android (`Camera2` / `CameraX` `ImageFormat.YUV_420_888`). Coeficientes derivados de `Kr = 0.299`, `Kb = 0.114` (ITU-R BT.601-7):
  ```text
  R = clamp(Y + 1.402    * (V - 128), 0, 255)
  G = clamp(Y - 0.344136 * (U - 128) - 0.714136 * (V - 128), 0, 255)
  B = clamp(Y + 1.772    * (U - 128), 0, 255)
  ```
- **`YuvRange::Limited` (selecionável):** segue **ITU-R BT.601-7 *studio swing*** (`Y ∈ [16, 235]`, `U, V ∈ [16, 240]`, compatível com `cv2.COLOR_YUV2RGB_NV21`, `COLOR_YUV2RGB_NV12` e `COLOR_YUV2RGB_I420` do OpenCV):
  ```text
  Y' = 1.16438356 * max(0, Y - 16)
  R  = clamp(Y' + 1.59602678 * (V - 128), 0, 255)
  G  = clamp(Y' - 0.39176229 * (U - 128) - 0.81296765 * (V - 128), 0, 255)
  B  = clamp(Y' + 2.01723214 * (U - 128), 0, 255)
  ```

### 3.2 Ponto fixo Q14 vs. `f32` e amostragem direta

- **Conversão para buffer `u8` (`convert_frame_to_rgb_into`):** utiliza aritmética inteira em ponto fixo `i32` **Q14** (escala `16 384`, arredondamento `+ 8192 >> 14`), evitando conversões `u8 ↔ f32` por pixel e garantindo erro máximo `≤ 1` nível em 8 bits contra OpenCV (`COLOR_YCrCb2RGB` e `COLOR_YUV2RGB_*`) em toda a grade `[0, 255]`.
- **Amostragem direta para inferência (`vultus-infer`):** o tensor `128×128` do detector e o recorte alinhado `112×112` do embedder são gerados amostrando diretamente os planos YUV com a transformação composta (rotação + desespelhamento + letterbox ou matriz inversa de Umeyama), **sem** alocar nem materializar imagem RGB intermediária em resolução cheia:
  - Para redução com fator `> 2.0` (`1 / scale > 2.0`), aplica-se pré-filtro de área **box `2×2` em espaço de sensor** (`sample_upright_box_rgb`), somando 4 amostras inteiras `(Y, U, V)` dentro da pegada do pixel de saída e executando uma única conversão BT.601 em `f32` graças à linearidade da matriz; caso contrário, usa-se amostragem bilinear em `f32` (`sample_upright_bilinear_rgb`).
  - Buffers reutilizáveis (`FrameScratch` / `BlazeFaceScratch` e APIs `*_into`) garantem **0 alocações de heap por frame em regime**.
