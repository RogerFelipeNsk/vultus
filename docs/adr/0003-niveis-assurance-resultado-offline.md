# 0003 — Níveis de assurance do resultado offline e vinculação não forjável

- **Status:** Aceito
- **Decidido por:** RogerFelipeNsk, 2026-12-15 — Opção B, conforme recomendação.
- **Data:** 2026-12-15

## Contexto

Conforme `docs/plans/plan.md` (§10, §16) e a revisão em `docs/plans/plan-revised.md` (P3, A1, A4), o SDK deve suportar verificação facial 1:1 offline. Contudo, em um dispositivo sob controle do atacante (com root, jailbreak ou ferramentas de hooking como Frida) e com código público/inspecionável, um retorno booleano simples ou uma assinatura digital cuja chave privada também reside no dispositivo pode ser forjado ou contornado em runtime.

Além disso, timestamp local do dispositivo não é fonte confiável para expiração de resultados offline críticos, e a atestação de plataforma (Play Integrity / App Attest) nem sempre está disponível offline ou é exigida em cenários de baixo risco.

## Opções consideradas

### Opção A — Retorno booleano ou payload assinado único sem níveis de assurance
- **Prós:** contrato de API mais simples para o integrador; menor esforço inicial de implementação no MVP.
- **Contras:** cria falsa sensação de segurança em cenários financeiros ou de alto risco; não distingue verificação offline vulnerável a hooking de verificação com atestação ou validação online; facilita bypass por retorno booleano mockado.

### Opção B — Níveis explícitos de assurance (`offline_unattested`, `offline_attested`, `online`) com payload assinado e vinculação opcional a chave de hardware (Keystore/Secure Enclave)
- **Prós:** comunica com honestidade o nível de garantia de cada resultado; permite ao integrador exigir nível mínimo conforme risco da operação; vincula a aprovação a uma operação criptográfica não forjável (liberação de chave protegida por hardware para assinar desafio ou decifrar segredo) quando disponível; antecipa o desenho criptográfico antes do MVP.
- **Contras:** aumenta a complexidade do contrato de resultado e exige fluxos distintos para dispositivos sem suporte forte de Keystore/Secure Enclave; requer especificação de expiração/nonce/gestão de chaves no threat model.

### Opção C — Exigir validação online com atestação em toda verificação crítica
- **Prós:** elimina o modelo de ameaça de execução puramente offline para cenários críticos.
- **Contras:** viola o requisito central de operação offline-first (`plan.md` §1, §3, §18) e bloqueia casos de uso legítimos sem conectividade.

## Recomendação

Adotar a **Opção B**: definir os três níveis explícitos de assurance (`offline_unattested` com declaração explícita de garantia baixa, `offline_attested` e `online`), estruturar o payload offline com assinatura, identificador de sessão, timestamp e nonce, e suportar vinculação criptográfica não forjável (liberação de chave protegida por hardware) configurável pela política de risco do integrador. A definição detalhada de validade temporal e rotação de chaves deve integrar o threat model no PoC/início do MVP.

## Consequências

- Integradores recebem sinal explícito sobre a força da evidência e não tratam verificação offline desprotegida como equivalente a validação online atestada.
- O threat model e o desenho criptográfico passam a ser bloqueadores de entrada do MVP/Alpha, definindo o contrato do resultado offline.
- Requer tratamento de fallback e política configurável para aparelhos antigos sem Keystore/Secure Enclave forte ou sem conectividade para atestação.

## Requisitos afetados

- `REQ-OFF-001`, `REQ-OFF-002`, `REQ-OFF-003`, `REQ-OFF-004`, `REQ-OFF-005`, `REQ-OFF-006`
- `REQ-TPL-003`, `REQ-SEC-003`, `REQ-SEC-006`
