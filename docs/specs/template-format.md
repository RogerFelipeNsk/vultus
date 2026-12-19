# Especificação do Formato Binário de Template (`vultus-core`)

Este documento especifica o formato binário versionado de template biométrico facial do Vultus (`REQ-TPL-004`, `REQ-TPL-005`, `REQ-PRV-003`, [ADR-0005](../adr/0005-template-versionado-selfie-e-novo-enrollment.md)).

> **Escopo:** Esta especificação cobre apenas a serialização canônica do template em memória/troca interna sem criptografia. O envelope cifrado autenticado em repouso (`REQ-TPL-002`) será especificado separadamente antes da fase Alpha.
> **Privacidade (D2):** Conforme [ADR-0005](../adr/0005-template-versionado-selfie-e-novo-enrollment.md), o template **nunca** armazena imagem, frame ou selfie original — apenas o vetor de características e metadados do modelo extrator.

## 1. Convenções gerais

- **Endianness:** todos os inteiros multi-byte (`u16`, `u32`) e elementos em ponto flutuante (`f32`) são codificados em **little-endian (LE)**.
- **Strings:** `model_name` e `model_version` são cadeias UTF-8 válidas, não vazias e com comprimento entre `1` e `255` bytes (sem terminador nulo `\0`).
- **Teto de dimensão:** `MAX_EMBEDDING_DIM = 4096` elementos (`16 384` bytes de payload de embedding). Valores acima desse teto ou iguais a `0` são rejeitados para evitar alocações desproporcionais.

## 2. Layout binário v1 (`format_version = 1`)

Sejam:
- `N = model_name_len` (`1 <= N <= 255`)
- `M = model_version_len` (`1 <= M <= 255`)
- `D = dimension` (`1 <= D <= 4096`)

| Offset (bytes) | Tamanho (bytes) | Campo | Tipo / Codificação | Valor esperado / Restrição |
|---|---:|---|---|---|
| `0` | `4` | `magic` | `[u8; 4]` | `b"VLTT"` (`0x56 0x4C 0x54 0x54`) |
| `4` | `2` | `format_version` | `u16` LE | `1` (`0x01 0x00`) |
| `6` | `2` | `model_name_len` | `u16` LE | `N`, com `1 <= N <= 255` |
| `8` | `N` | `model_name` | UTF-8 (`[u8; N]`) | UTF-8 válido, não vazio |
| `8 + N` | `2` | `model_version_len` | `u16` LE | `M`, com `1 <= M <= 255` |
| `10 + N` | `M` | `model_version` | UTF-8 (`[u8; M]`) | UTF-8 válido, não vazio |
| `10 + N + M` | `1` | `element_type` | `u8` | `0x01` (IEEE-754 `f32` little-endian) |
| `11 + N + M` | `4` | `dimension` | `u32` LE | `D`, com `1 <= D <= 4096` |
| `15 + N + M` | `4 * D` | `embedding` | `[f32; D]` LE | Exatamente `D` floats finitos (`!is_nan() && !is_infinite()`), com norma L2 > 0 |

Tamanho total exato de um registro v1 válido: `15 + N + M + 4 * D` bytes.

## 3. Regras obrigatórias do decodificador (`Template::decode`)

O decodificador **nunca** deve entrar em pânico nem alocar memória proporcional a um campo de comprimento ainda não validado contra o tamanho real do slice de entrada.

Um buffer de entrada deve ser rejeitado com erro (`ErrorCode::TemplateFormatError`) em qualquer uma das condições abaixo:

1. **Buffer menor que o cabeçalho mínimo** (menos de `15` bytes) ou truncado em qualquer campo.
2. **Magic inválido:** bytes `0..4` diferentes de `b"VLTT"`.
3. **Versão desconhecida:** `format_version != 1`.
4. **Comprimentos de modelo inválidos:** `model_name_len` ou `model_version_len` igual a `0`, maior que `255`, ou excedendo os bytes restantes no buffer.
5. **UTF-8 inválido:** `model_name` ou `model_version` não são UTF-8 válido.
6. **Tipo de elemento desconhecido:** `element_type != 0x01`.
7. **Dimensão inválida:** `dimension == 0` ou `dimension > 4096`, ou quantidade de bytes restantes menor que `dimension * 4` (verificado com aritmética sem overflow **antes** de alocar o `Vec<f32>`).
8. **Dados sobrando (trailing bytes):** qualquer byte restante após `15 + N + M + 4 * D`.
9. **Vetor inválido:** qualquer elemento `f32` não finito (`NaN`, `+∞`, `-∞`) ou embedding com norma L2 igual a zero.

## 4. Evolução e versões futuras

- O campo `format_version` (`u16` LE no offset `4`) identifica exclusivamente a estrutura binária do registro.
- Alterações incompatíveis de layout, novos campos ou novos tipos de elemento (`element_type`) **devem** incrementar `format_version` (`2`, `3`, ...).
- Um decodificador que implementa apenas v1 **deve rejeitar explicitamente** qualquer versão desconhecida (`format_version != 1`), sem ignorar bytes nem tentar leitura parcial.
- Comparações entre templates de modelos ou versões de modelo extrator diferentes (`ModelId`) continuam bloqueadas mesmo que ambos usem `format_version = 1` (`REQ-TPL-004`).

## 5. Vetor de referência (*golden file*)

O arquivo de teste `crates/vultus-core/tests/data/template_v1.bin` armazena um template v1 canônico com:
- `model_name = "vultus-stub-embedder"` (`N = 20`)
- `model_version = "1.0.0"` (`M = 5`)
- `element_type = 0x01` (`f32` LE)
- `dimension = 4`
- `embedding = [0.5_f32, -0.5_f32, 0.5_f32, 0.5_f32]` (norma L2 = `1.0`)

Composição esperada (`15 + 20 + 5 + 16 = 56` bytes):
- `0..4`: `56 4C 54 54` (`"VLTT"`)
- `4..6`: `01 00` (`version = 1`)
- `6..8`: `14 00` (`N = 20`)
- `8..28`: `"vultus-stub-embedder"` em UTF-8
- `28..30`: `05 00` (`M = 5`)
- `30..35`: `"1.0.0"` em UTF-8
- `35..36`: `01` (`element_type = f32 LE`)
- `36..40`: `04 00 00 00` (`dimension = 4`)
- `40..56`: `00 00 00 3F  00 00 00 BF  00 00 00 3F  00 00 00 3F` (`[0.5, -0.5, 0.5, 0.5]` LE)
