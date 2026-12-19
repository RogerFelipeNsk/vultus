# Catálogo de Modelos, Datasets e Runtimes (`models/registry.toml`)

Este diretório documenta o esquema formal, as listas de licenças e as regras determinísticas de classificação do catálogo [`models/registry.toml`](../../models/registry.toml). O próximo passo (`gate models` em `xtask`) deve implementar estas regras diretamente sem ambiguidade.

---

## 1. Esquema do `models/registry.toml`

Versão atual do esquema: `schema_version = 1` (inteiro obrigatório na raiz).

### 1.1 `[[model]]`

| Campo | Tipo | Obrigatório | Valores / Regras |
|---|---|---|---|
| `id` | string | sim | Único em `[[model]]`; regex `^[a-z0-9-]+$` |
| `task` | enum | sim | `detection` \| `landmarks` \| `quality` \| `recognition` \| `pad` \| `eye_state` \| `head_pose` \| `deepfake` |
| `name` | string | sim | Nome legível do modelo |
| `upstream` | string (URL) | sim | Repositório ou página oficial |
| `version` | string | sim | Versão, tag, pacote ou commit avaliado |
| `format` | array[enum] | sim | Subconjunto não vazio de `onnx` \| `tflite` \| `ncnn` \| `pytorch` \| `other` |
| `size_mb` | float \| `"unknown"` | sim | Tamanho do arquivo de pesos em MB (base 10: `bytes / 1_000_000`) ou `"unknown"` |
| `input` | string | sim | Dimensão e espaço de cor esperados (ex.: `"112x112 RGB"`) ou `"unknown"` |
| `code_license` | string | sim | Identificador das listas `PERMISSIVE`, `RESTRICTIVE`, `REVIEW`, ou `"unknown"` |
| `weights_license` | string | sim | Identificador das listas `PERMISSIVE`, `RESTRICTIVE`, `REVIEW`, ou `"unknown"` |
| `training_data` | array[string] | sim | Lista de `id`s existentes em `[[dataset]]`; `[]` se desconhecido/não documentado |
| `reported_quality` | string | sim | Métrica + benchmark + fonte primária, ou `"unknown"` |
| `mobile_fit` | enum | sim | `good` \| `possible` \| `poor` \| `unknown` |
| `classification` | enum | sim | `green` \| `yellow` \| `red` \| `unknown` (derivado mecanicamente pela §3) |
| `rationale` | string | sim | Justificativa objetiva da classificação e adequação mobile |
| `legal_questions` | array[string] | sim | Lista de perguntas para revisão jurídica (obrigatória e não vazia se `classification` ∈ `{"yellow", "unknown"}` ou licença ∈ `REVIEW`) |

#### `[[model.evidence]]`

Cada `[[model]]` deve conter ao menos uma evidência para `field = "code_license"` e ao menos uma para `field = "weights_license"`. Modelos `green` exigem ainda evidência para `field = "training_data"` apontando para fonte do titular.

| Campo | Tipo | Obrigatório | Regras |
|---|---|---|---|
| `field` | string | sim | Nome do campo sustentado (`code_license`, `weights_license`, `training_data`, `reported_quality` etc.) |
| `url` | string (URL) | sim | Fonte primária (para modelos `green`, obrigatoriamente domínio/organização do titular para `weights_license` e `training_data`) |
| `accessed` | string | sim | Data no formato `AAAA-MM-DD` |
| `quote` | string | sim | Trecho literal ≤ 300 caracteres que prova exatamente o valor do campo |
| `location` | string | condicional | Obrigatório para PDFs e páginas dinâmicas JS (ex.: `"pdf p.2"`, `"seção Privacy"`) |

### 1.2 `[[dataset]]`

| Campo | Tipo | Obrigatório | Valores / Regras |
|---|---|---|---|
| `id` | string | sim | Único em `[[dataset]]`; regex `^[a-z0-9-]+$` |
| `name` | string | sim | Nome oficial do dataset |
| `url` | string (URL) | sim | Página oficial, repositório ou publicação primária |
| `license` | string | sim | Termos publicados ou identificador (`CC-BY-4.0`, `CC-BY-NC-ND-4.0`, `non-commercial`, `MIT`, `proprietary-consented`, `none`, `unknown` etc.) |
| `commercial_use` | enum | sim | `yes` \| `no` \| `unclear` \| `unknown` |
| `consent_documented` | enum | sim | `yes` \| `no` \| `unknown` |
| `withdrawn` | bool | sim | `true` se retirado de circulação pelos autores/titular; caso contrário `false` |
| `use_in_project` | array[enum] | sim | Subconjunto não vazio de `train` \| `eval` \| `none` (se `none`, não combinar com `train`/`eval`) |
| `notes` | string | sim | Proveniência, restrições de publicação de resultados e escopo permitido |

#### `[[dataset.evidence]]`

Todo `[[dataset]]` exige ao menos uma evidência para `field = "license"`. Além disso, **todo dataset referenciado por um modelo `green`** deve ter evidências próprias para `field = "commercial_use"` e `field = "consent_documented"` provenientes do titular; sem evidência própria, nenhum desses campos pode assumir `"yes"`.

### 1.3 `[[runtime]]`

| Campo | Tipo | Obrigatório | Valores / Regras |
|---|---|---|---|
| `id` | string | sim | Único em `[[runtime]]`; regex `^[a-z0-9-]+$` |
| `name` | string | sim | Nome oficial do runtime |
| `license` | string | sim | Identificador de licença (SPDX quando possível) |
| `platforms` | array[string] | sim | Ex.: `["android", "ios", "linux", "macos", "windows", "wasm"]` |
| `accelerators` | array[string] | sim | Backends/delegates documentados (marcar descontinuados em `notes`) |
| `notes` | string | sim | Observações de empacotamento, tamanho, FFI Rust e descontinuação (ex.: NNAPI no Android 15) |

#### `[[runtime.evidence]]`

Todo `[[runtime]]` exige ao menos uma evidência para `field = "license"` (e recomendadas para `accelerators` quando houver descontinuação).

---

## 2. Listas de licenças

As listas canônicas `PERMISSIVE`, `RESTRICTIVE` e `REVIEW` residem exclusivamente em [`models/licenses.toml`](../../models/licenses.toml) (arrays `permissive`, `restrictive` e `review`), que é a fonte única consumida pelo gate `models` em `xtask`.

### 2.1 `PERMISSIVE`

Definida em [`models/licenses.toml`](../../models/licenses.toml) (`permissive`): licenças compatíveis com uso comercial, modificação e redistribuição embutida em SDK/app proprietário ou *source-available*, sem contaminação por copyleft forte nem restrição não comercial (com preservação de atribuição quando aplicável, ex.: `CC-BY-4.0`).

### 2.2 `RESTRICTIVE` (`red` automático)

Definida em [`models/licenses.toml`](../../models/licenses.toml) (`restrictive`): termos incompatíveis com distribuição comercial embutida sem negociação de licença adicional (restrição não comercial/acadêmica, copyleft forte/*share-alike* ou ausência de licença).

### 2.3 `REVIEW` (`unknown` automático + `legal_questions` obrigatório)

Definida em [`models/licenses.toml`](../../models/licenses.toml) (`review`): licenças com obrigações condicionais (copyleft fraco/por arquivo, cláusulas comportamentais/uso responsável ou termos customizados) que exigem análise jurídica antes de uso comercial embutido.

Qualquer identificador fora de `PERMISSIVE ∪ RESTRICTIVE ∪ REVIEW` (incluindo `"unknown"`) cai no ramo `unknown`.

---

## 3. Regra de derivação determinística de `classification`

A classificação final de cada `[[model]]` é **derivada** dos campos (`code_license`, `weights_license`, `training_data` e atributos dos `[[dataset]]` referenciados). O pior fator vence na seguinte ordem estrita de precedência:

```python
def derive_classification(model: dict, datasets_by_id: dict[str, dict]) -> str:
    code_lic = model["code_license"]
    weights_lic = model["weights_license"]

    # 1. Restrição explícita em código ou pesos -> red
    if code_lic in RESTRICTIVE or weights_lic in RESTRICTIVE:
        return "red"

    # 2. Licença desconhecida ou em lista REVIEW (ou não reconhecida) -> unknown
    if (
        code_lic == "unknown"
        or weights_lic == "unknown"
        or code_lic in REVIEW
        or weights_lic in REVIEW
        or code_lic not in PERMISSIVE
        or weights_lic not in PERMISSIVE
    ):
        return "unknown"

    # 3. Código e pesos permissivos: verificar dados de treino
    training_ids = model["training_data"]
    if not training_ids:
        return "yellow"

    for ds_id in training_ids:
        ds = datasets_by_id[ds_id]
        if (
            ds["withdrawn"] is True
            or ds["commercial_use"] in {"no", "unclear", "unknown"}
            or ds["consent_documented"] in {"no", "unknown"}
        ):
            return "yellow"

    # 4. Todos os requisitos atendidos -> green
    return "green"
```

### Regras complementares para implementação do gate `models`

1. **Separação código vs. pesos:** O arquivo `LICENSE` na raiz de um repositório cobre apenas `code_license`, salvo menção explícita aos pesos. Restrições em `README`, `model_zoo` ou *model card* (ex.: `non-commercial` ou `CC-BY-NC-SA-4.0`) governam `weights_license`.
2. **Integridade referencial:** Todo `id` em `model.training_data` deve existir em `[[dataset]]`. Todos os `id`s em `[[model]]`, `[[dataset]]` e `[[runtime]]` devem ser únicos dentro de sua respectiva lista.
3. **Evidência mínima:**
   - Todo `[[model]]` tem evidência para `code_license` e `weights_license`, com `url`, `accessed` e `quote` não vazios e `len(quote) <= 300`.
   - Todo `[[dataset]]` tem evidência para `license`; datasets ligados a modelos `green` têm também evidências para `commercial_use` e `consent_documented`.
   - Todo `[[model]]` com `classification == "unknown"` ou licença em `REVIEW` tem `len(legal_questions) >= 1`.
4. **Gate da shortlist:** Apenas modelos `classification == "green"` são elegíveis para distribuição comercial direta sem parecer jurídico prévio. Modelos `yellow` exigem parecer jurídico ou substituição por treino próprio/licença comercial antes de distribuição.
