# 0004 — Política de telemetria: zero envio por padrão e escopo opt-in

- **Status:** Aceito
- **Decidido por:** RogerFelipeNsk, 2026-12-15 — Opção B, conforme recomendação.
- **Data:** 2026-12-15

## Contexto

Conforme `docs/plans/plan.md` (§11, §18) e a revisão em `docs/plans/plan-revised.md` (L6), o Vultus adota o princípio offline-first e minimização de dados biométricos desde o desenho. Entretanto, o documento de requisitos não declarava explicitamente se o SDK realiza algum envio padrão de telemetria, métricas operacionais ou diagnósticos quando inicializado em aplicativos de integradores.

Sem uma definição formal, integradores e auditorias de privacidade/LGPD não conseguem verificar se o binário realiza chamadas de rede ocultas ou se coleta identificadores de dispositivo sem ciência do controlador.

## Opções consideradas

### Opção A — Telemetria operacional mínima ativa por padrão (opt-out)
- **Prós:** fornece dados automáticos de crash e latência em campo para evolução do produto.
- **Contras:** contradiz o princípio offline-first; gera tráfego de rede inesperado em fluxos offline; introduz risco de conformidade LGPD e desconfiança de integradores de segurança/finanças mesmo sem envio de biometria.

### Opção B — Zero telemetria por padrão, com módulo de métricas locais e envio estritamente opt-in livre de dados biométricos
- **Prós:** garante comportamento 100% offline e previsível por padrão; simplifica conformidade LGPD e revisão de privacidade por integradores; permite que integradores que desejam observabilidade habilitem explicitamente o envio de métricas técnicas agregadas sem imagens ou embeddings.
- **Contras:** reduz visibilidade passiva sobre falhas em campo quando o integrador não habilita o canal opt-in ou não usa o backend de referência.

### Opção C — Proibir qualquer mecanismo de telemetria no SDK, delegando tudo ao aplicativo integrador
- **Prós:** superfície de rede mínima absoluta no SDK.
- **Contras:** dificulta padronizar métricas operacionais comparáveis (latência, taxa de falhas por aparelho, versão de modelo) quando o integrador usa o backend de referência ou solicita diagnóstico assistido.

## Recomendação

Adotar a **Opção B**: declarar formalmente que o SDK não envia nenhum dado, evento ou telemetria por padrão; disponibilizar apenas emissão local de métricas estruturadas para o integrador e canal de envio remoto estritamente **opt-in**, com schema auditável que proíbe imagens faciais, frames, embeddings ou templates biométricos.

## Consequências

- Auditorias de rede em modo padrão não observarão conexões externas originadas pelo SDK durante enrollment ou verificação offline.
- Integradores mantêm controle integral sobre coleta, base legal e retenção de qualquer métrica operacional enviada ao backend de referência ou observabilidade própria.
- Exige definição de schema explícito de eventos opt-in e testes automatizados garantindo ausência de tráfego externo e de dados biométricos em logs/métricas.

## Requisitos afetados

- `REQ-PRV-001`, `REQ-PRV-002`, `REQ-PRV-003`, `REQ-PRV-004`
