<!-- GERADO AUTOMATICAMENTE POR `cargo xtask docs --write`. NÃO EDITE À MÃO. -->

# Requisitos e Rastreabilidade — Vultus

> Documento gerado automaticamente a partir de [requirements.toml](requirements.toml), [targets.toml](targets.toml) e [coverage.toml](coverage.toml). Não edite manualmente.

## 1. Resumo quantitativo

Total de requisitos: **115**

### Por fase (`phase`)

| Fase | Quantidade |
|---|---:|
| `poc` | 27 |
| `mvp` | 24 |
| `alpha` | 45 |
| `beta` | 14 |
| `v1` | 5 |
| **Total** | **115** |

### Por status (`status`)

| Status | Quantidade |
|---|---:|
| `accepted` | 111 |
| `proposed` | 4 |
| `deferred` | 0 |
| **Total** | **115** |

### Por tipo (`kind`)

| Tipo | Quantidade |
|---|---:|
| `functional` | 40 |
| `performance` | 6 |
| `security` | 25 |
| `privacy` | 6 |
| `compliance` | 9 |
| `quality` | 24 |
| `constraint` | 5 |
| **Total** | **115** |

### Por área

| Área | Quantidade |
|---|---:|
| `BCK` | 6 |
| `CAP` | 10 |
| `ENR` | 7 |
| `LCY` | 5 |
| `LEG` | 5 |
| `LIV` | 8 |
| `MOD` | 7 |
| `OFF` | 6 |
| `PLT` | 9 |
| `POL` | 5 |
| `PRF` | 6 |
| `PRV` | 8 |
| `QA` | 11 |
| `REL` | 5 |
| `SEC` | 7 |
| `TPL` | 5 |
| `VER` | 5 |
| **Total** | **115** |

## 2. Requisitos por área

### Área `BCK` (6)

| ID | Título | Declaração | Tipo | Prioridade | Fase | Status | Verificação | Fontes | ADRs | Notas |
|---|---|---|---|---|---|---|---|---|---|---|
| `REQ-BCK-001` | Backend de referência em Go opcional e independente do core | O backend de referência deve ser implementado inicialmente em Go como componente separado e opcional, sem acoplamento obrigatório para operação offline do core Rust, verificável pela ausência de dependências de rede obrigatórias em `crates/vultus-core`. | `functional` | `must` | `alpha` | `accepted` | `inspection` | plan.md §1, plan.md §10, plan.md §18, plan.md §3 | - | Contratos independentes da linguagem permitem substituição do servidor. |
| `REQ-BCK-002` | Gerenciamento de usuários no backend de referência | O backend de referência deve prover endpoints autenticados para cadastro, consulta e ciclo de vida de usuários associados às aplicações integradoras. | `functional` | `must` | `alpha` | `accepted` | `test` | plan.md §10 | - | Escopo inicial previsto para fase Alpha. |
| `REQ-BCK-003` | Gerenciamento de aplicações, chaves e políticas no backend | O backend de referência deve prover operações para gerenciar aplicações integradoras, chaves públicas/de assinatura e distribuição de políticas de segurança. | `functional` | `must` | `alpha` | `accepted` | `test` | plan.md §10 | - | Centraliza políticas quando o integrador opta por backend. |
| `REQ-BCK-004` | Endpoints de sincronização cifrada e revogação no backend | O backend de referência deve prover endpoints para sincronizar templates cifrados e registrar ou consultar revogações de dispositivos. | `functional` | `must` | `alpha` | `accepted` | `test` | plan.md §10 | - | O servidor recebe somente templates cifrados, nunca biometria em texto claro. |
| `REQ-BCK-005` | Auditoria e observabilidade operacional no backend | O backend de referência deve registrar eventos de auditoria rastreáveis e exportar métricas operacionais sem persistir dados biométricos brutos nos logs. | `quality` | `must` | `alpha` | `accepted` | `test` | plan.md §10, plan.md §11 | - | Observabilidade respeita minimização biométrica. |
| `REQ-BCK-006` | Especificação OpenAPI com autenticação, idempotência e rate limit | Antes de liberar o backend Alpha, o repositório deve incluir especificação OpenAPI versionada em `docs/` definindo autenticação, chaves de idempotência para mutações e limites de rate limit, verificável por inspeção do arquivo de contrato. | `quality` | `must` | `alpha` | `proposed` | `inspection` | plan.md §16, plan.md §3 | - | Contratos de API independentes da linguagem do servidor. |

### Área `CAP` (10)

| ID | Título | Declaração | Tipo | Prioridade | Fase | Status | Verificação | Fontes | ADRs | Notas |
|---|---|---|---|---|---|---|---|---|---|---|
| `REQ-CAP-001` | Captura automática de selfie por qualidade | O SDK deve disparar a captura automática da face assim que os critérios configurados de enquadramento e qualidade forem atendidos, sem exigir ação manual do usuário. | `functional` | `must` | `mvp` | `accepted` | `test` | plan.md §1, plan.md §3, plan.md §5 | - | Fluxo padrão de captura automática no enrollment e na verificação. |
| `REQ-CAP-002` | Captura nativa no Android via CameraX | A integração de captura no Android deve utilizar a API nativa CameraX para adquirir frames e encaminhá-los ao core Rust. | `functional` | `must` | `poc` | `accepted` | `demo` | plan.md §18, plan.md §3, plan.md §4 | - | Android é a plataforma piloto definida para o PoC e MVP. |
| `REQ-CAP-003` | Captura nativa no iOS via AVFoundation | A integração de captura no iOS deve utilizar o framework nativo AVFoundation para adquirir frames e encaminhá-los ao core Rust. | `functional` | `must` | `beta` | `accepted` | `demo` | plan.md §18, plan.md §3, plan.md §4 | ADR-0009 | Spike mínimo de compilação e inferência em iOS é antecipado para o PoC. |
| `REQ-CAP-004` | Feedback de orientação facial em tempo real | O SDK deve emitir em tempo real eventos estruturados de orientação cobrindo rosto fora da área, distância inadequada, iluminação insuficiente, movimento excessivo, múltiplos rostos, olhos fechados, ângulo inadequado e reflexos ou obstruções. | `functional` | `must` | `mvp` | `accepted` | `test` | plan.md §1, plan.md §5 | - | Sinalização de olhos fechados aplica-se quando relevante ao estágio ou desafio. |
| `REQ-CAP-005` | Interface padrão personalizável | O SDK deve disponibilizar interface gráfica pronta de captura com parâmetros configuráveis de estilo e textos pelo aplicativo integrador. | `functional` | `must` | `mvp` | `accepted` | `demo` | plan.md §3, plan.md §5 | - | Permite adoção rápida sem exigir construção de tela própria. |
| `REQ-CAP-006` | API headless de eventos e estados de captura | O SDK deve expor stream ou callbacks públicos de eventos e estados de captura para que integradores construam interface própria sobre o core. | `functional` | `must` | `mvp` | `accepted` | `test` | plan.md §3, plan.md §5 | - | Desacopla a lógica de captura da camada visual. |
| `REQ-CAP-007` | Limite configurável de tentativas por política de risco | O fluxo de captura e autenticação deve impor um número máximo de tentativas configurável conforme o perfil de risco da operação. | `functional` | `must` | `mvp` | `accepted` | `test` | plan.md §5 | - | Evita tentativas ilimitadas contra captura e verificação. |
| `REQ-CAP-008` | Timeout global de sessão de captura | Cada sessão de captura deve aplicar um timeout global configurável, encerrando o fluxo com estado determinístico ao atingir o prazo. | `functional` | `must` | `mvp` | `accepted` | `test` | plan.md §5 | - | Impede sessões abertas indefinidamente na câmera. |
| `REQ-CAP-009` | Orientações acionáveis em falhas de captura | Ao falhar por qualidade ou timeout, o SDK deve retornar código específico e orientação acionável sobre a causa sempre que a exposição do motivo não comprometer controles antifraude. | `functional` | `must` | `mvp` | `accepted` | `test` | plan.md §5 | - | Evita mensagens genéricas quando a causa for segura para o usuário final. |
| `REQ-CAP-010` | Especificação de acessibilidade e internacionalização na UI | Os requisitos de acessibilidade (leitores de tela e contraste) e o catálogo de idiomas das mensagens de captura devem estar especificados em documentação dedicada em `docs/` antes da fase Beta. | `quality` | `should` | `beta` | `proposed` | `inspection` | plan.md §16 | - | Inspeção do documento de especificação de UX e tabelas de localização em `docs/`. |

### Área `ENR` (7)

| ID | Título | Declaração | Tipo | Prioridade | Fase | Status | Verificação | Fontes | ADRs | Notas |
|---|---|---|---|---|---|---|---|---|---|---|
| `REQ-ENR-001` | Fluxo de enrollment offline completo | O SDK deve executar captura facial, avaliação de qualidade, liveness conforme política e criação de template de enrollment sem depender de conexão com backend. | `functional` | `must` | `mvp` | `accepted` | `test` | plan.md §1, plan.md §2, plan.md §5 | - | Fluxo básico offline obrigatório. |
| `REQ-ENR-002` | Validação de qualidade antes da aceitação no enrollment | O fluxo de enrollment deve exigir aprovação pelo avaliador de qualidade facial antes de aceitar qualquer captura para extração de template. | `functional` | `must` | `mvp` | `accepted` | `test` | plan.md §2, plan.md §5 | - | Reduz templates degradados e FTE/FRR posteriores. |
| `REQ-ENR-003` | Protocolo e número de capturas de enrollment definidos no PoC | O protocolo definitivo de enrollment, fixando o número de capturas e regras de consistência entre frames, deve ser publicado em especificação técnica em `docs/` após experimentos no PoC. | `quality` | `must` | `poc` | `accepted` | `eval` | plan.md §16, plan.md §5 | ADR-0005 | Avaliação experimental decide entre captura única ou múltiplas poses/ângulos. |
| `REQ-ENR-004` | Suporte a múltiplos templates por usuário | O modelo de identidade do SDK deve permitir armazenar e consultar um ou mais templates biométricos vinculados ao mesmo usuário. | `functional` | `must` | `mvp` | `accepted` | `test` | plan.md §5, plan.md §9 | - | Suporta múltiplas capturas de referência ou transição de versões. |
| `REQ-ENR-005` | Atualização facial e novo enrollment configuráveis | O SDK deve disponibilizar operação configurável para atualizar ou substituir templates em novo enrollment de usuário já cadastrado. | `functional` | `must` | `alpha` | `accepted` | `test` | plan.md §5, plan.md §9 | ADR-0005 | Sujeito à política de proteção contra account takeover (REQ-ENR-006). |
| `REQ-ENR-006` | Autorização prévia no novo enrollment contra account takeover | A política de atualização e novo enrollment deve exigir verificação biométrica positiva contra o template existente ou prova explícita de autenticação externa antes de alterar templates vinculados ao usuário. | `security` | `must` | `alpha` | `accepted` | `test` | plan-revised.md A4, plan-revised.md P4 | ADR-0005 | Mitiga sequestro de conta por re-enrollment não autorizado. |
| `REQ-ENR-007` | Exclusão de validação civil e foto de documento no MVP | Os contratos públicos do SDK até o MVP não devem incluir módulo de validação de identidade civil nem comparação contra foto de documento, verificável pela inspeção das APIs públicas em `crates/`. | `constraint` | `must` | `mvp` | `accepted` | `inspection` | plan.md §1, plan.md §2 | - | Validação civil do primeiro cadastro cabe ao fluxo integrador. |

### Área `LCY` (5)

| ID | Título | Declaração | Tipo | Prioridade | Fase | Status | Verificação | Fontes | ADRs | Notas |
|---|---|---|---|---|---|---|---|---|---|---|
| `REQ-LCY-001` | Identificador externo ou geração interna de identidade | A API de ciclo de vida deve aceitar identificador externo fornecido pelo integrador ou gerar identificador interno único quando omitido. | `functional` | `must` | `mvp` | `accepted` | `test` | plan.md §5, plan.md §9 | - | Flexibilidade para apps com ou sem cadastro prévio. |
| `REQ-LCY-002` | API rastreável de exclusão de templates | O SDK deve expor operação rastreável para exclusão de templates associados a um identificador de usuário no armazenamento local. | `functional` | `must` | `alpha` | `accepted` | `test` | plan.md §11, plan.md §2, plan.md §9 | - | Atende requisitos de ciclo de vida e direitos do titular. |
| `REQ-LCY-003` | API rastreável de revogação de dispositivos | O sistema deve expor operação para revogar um dispositivo associado a uma identidade, invalidando seu uso em futuras sincronizações e autenticações online. | `functional` | `must` | `alpha` | `accepted` | `test` | plan.md §11, plan.md §2, plan.md §9 | - | Complementada por especificação de propagação offline (REQ-LCY-005). |
| `REQ-LCY-004` | Operação em dispositivo isolado com sincronização opcional | O SDK deve operar integralmente em dispositivos isolados sem sincronização e oferecer sincronização opcional cifrada de templates e metadados quando configurada. | `functional` | `must` | `alpha` | `accepted` | `test` | plan.md §2, plan.md §9 | - | Sincronização permanece estritamente opcional. |
| `REQ-LCY-005` | Especificação de propagação offline e resolução de conflitos | Antes da fase Alpha, documento de arquitetura deve especificar versionamento de sincronização, resolução de conflitos e propagação de revogações para dispositivos offline. | `quality` | `must` | `alpha` | `accepted` | `analysis` | plan.md §9 | ADR-0005 | Evita divergência entre dispositivos sincronizados após revogação ou re-enrollment. |

### Área `LEG` (5)

| ID | Título | Declaração | Tipo | Prioridade | Fase | Status | Verificação | Fontes | ADRs | Notas |
|---|---|---|---|---|---|---|---|---|---|---|
| `REQ-LEG-001` | Auditoria de licença de modelos, pesos e datasets antes de benchmark | Todo modelo pré-treinado, arquivo de pesos e dataset candidato no PoC deve estar registrado em `models/registry.toml` com `classification = "green"` (ou exceção registrada em ADR) antes da execução de benchmarks, verificável por inspeção do registro. | `compliance` | `must` | `poc` | `accepted` | `inspection` | plan-revised.md A2, plan-revised.md P1, plan.md §16, plan.md §17, plan.md §7 | ADR-0008 | Impede investimento em pesos derivados de datasets não comerciais (ex.: MS1M/WebFace). |
| `REQ-LEG-002` | Repositório privado e licença proprietária provisória antes da revisão jurídica | O repositório deve permanecer privado usando licença proprietária provisória (`LICENSE` e `LicenseRef-Proprietary` com `publish = false`) até definição jurídica formal prévia ao primeiro push público, verificável pelo gate `cargo xtask policy` e `ADR-0001`. | `compliance` | `must` | `poc` | `accepted` | `inspection` | plan-revised.md A2, plan-revised.md P2, plan.md §14, plan.md §16 | ADR-0001 | Commits públicos antigos sem licença clara são juridicamente irretratáveis. |
| `REQ-LEG-003` | Definição jurídica dos termos source-available e escopo de derivados | Antes da publicação externa do código, parecer jurídico documentado em `docs/` deve definir os termos definitivos (source-available ou dual licensing), esclarecendo se aplicativos comerciais que embutem o SDK configuram derivados proibidos de revenda, verificável por inspeção do documento jurídico e `LICENSE`. | `compliance` | `must` | `beta` | `accepted` | `inspection` | plan-revised.md P2, plan.md §14, plan.md §16 | ADR-0001 | Compatibilizar também com licenças das dependências via `deny.toml`. |
| `REQ-LEG-004` | Governança centralizada sem contribuições externas iniciais | O projeto deve manter aprovação centralizada de mudanças e releases oficiais, declarando explicitamente que não aceita contribuições externas inicialmente, verificável por inspeção de `CONTRIBUTING.md` e políticas do repositório. | `compliance` | `must` | `v1` | `accepted` | `inspection` | plan.md §14 | ADR-0001 | Preserva controle sobre o modelo comercial e IP durante fases iniciais. |
| `REQ-LEG-005` | Proibição de alegações absolutas ou certificação sem evidência | Documentação técnica, `README.md` e especificações não devem declarar certificação oficial, conformidade normativa ou resistência infalível a fraudes sem referenciar relatório de avaliação independente correspondente, verificável por inspeção em `docs/` e `README.md`. | `compliance` | `must` | `poc` | `accepted` | `inspection` | plan.md §1, plan.md §11, plan.md §17, plan.md §18, plan.md §6 | ADR-0007 | Inclui publicação obrigatória de escopo, resultados e limitações conhecidas. |

### Área `LIV` (8)

| ID | Título | Declaração | Tipo | Prioridade | Fase | Status | Verificação | Fontes | ADRs | Notas |
|---|---|---|---|---|---|---|---|---|---|---|
| `REQ-LIV-001` | Análise inicial por liveness passivo | O pipeline de verificação e enrollment deve executar análise de liveness passivo sobre a captura facial antes de acionar desafios ativos. | `security` | `must` | `mvp` | `accepted` | `eval` | plan.md §1, plan.md §6 | - | Minimiza fricção para usuários legítimos antes de desafios ativos. |
| `REQ-LIV-002` | Desafios ativos sob política de risco | O SDK deve solicitar desafios ativos de liveness quando a política configurada exigir confirmação adicional após a análise passiva. | `security` | `must` | `alpha` | `accepted` | `test` | plan.md §1, plan.md §6 | - | Ativação condicionada ao risco ou resultado passivo inconclusivo. |
| `REQ-LIV-003` | Desafios ativos dinâmicos e configuráveis | O módulo de liveness ativo deve suportar seleção dinâmica e sequência configurável entre os desafios de virar a cabeça, aproximar/afastar o rosto, piscar e expressões faciais conforme suporte dos modelos. | `functional` | `must` | `alpha` | `accepted` | `test` | plan.md §6 | - | Ordem e subconjunto configuráveis por política. |
| `REQ-LIV-004` | Detecção de ataques de apresentação físicos e em tela | O módulo de PAD deve ser avaliado contra ataques por fotografia impressa, fotografia em tela, replay de vídeo e máscaras/artefatos físicos com eficácia medida por cenários e indicadores documentados. | `security` | `must` | `alpha` | `accepted` | `eval` | plan.md §1, plan.md §6 | - | Eficácia medida por cenários documentados, sem alegação de infalibilidade. |
| `REQ-LIV-005` | Mitigação contra câmeras virtuais e injeção de frames | As camadas de captura nativa e validação de pipeline devem detectar sinais de câmera virtual, injeção/substituição de frames e manipulação do pipeline de captura. | `security` | `must` | `alpha` | `accepted` | `test` | plan.md §1, plan.md §6 | - | Complementa o PAD óptico na camada de captura. |
| `REQ-LIV-006` | Avaliação contra deepfakes e mídia sintética | A suíte de avaliação antifraude deve executar cenários controlados com deepfakes e mídia sintética e publicar APCER/BPCER obtidos antes da versão 1.0. | `security` | `should` | `beta` | `accepted` | `eval` | plan.md §6 | ADR-0007 | Avaliação contínua diante da evolução de mídia sintética. |
| `REQ-LIV-007` | Coleta de sinais de root, jailbreak e emulador | O módulo de risco de dispositivo deve detectar indicadores de execução sob root, jailbreak ou emulador e expô-los como sinal estruturado para a política de decisão. | `security` | `must` | `alpha` | `accepted` | `test` | plan.md §6 | - | Complementa, sem substituir, atestação de plataforma. |
| `REQ-LIV-008` | Configuração explícita de política antifraude | A estrutura de política do SDK deve permitir configurar habilitação de liveness passivo/ativo, limite e sequência de desafios, tratamento de root/jailbreak/emulador e exigência de atestação. | `functional` | `must` | `alpha` | `accepted` | `test` | plan.md §6 | - | Política parametrizável pelo integrador sem recompilar o core. |

### Área `MOD` (7)

| ID | Título | Declaração | Tipo | Prioridade | Fase | Status | Verificação | Fontes | ADRs | Notas |
|---|---|---|---|---|---|---|---|---|---|---|
| `REQ-MOD-001` | Abstração substituível de runtime de inferência | A camada de modelos do core Rust deve isolar o motor de inferência atrás de interface abstrata permitindo trocar o runtime sem alterar a API pública do core. | `functional` | `must` | `poc` | `accepted` | `test` | plan.md §18, plan.md §3, plan.md §7 | ADR-0009 | Evita aprisionamento a um único runtime de ML. |
| `REQ-MOD-002` | Execução adaptativa com fallback automático para CPU | O runtime de inferência deve suportar execução em CPU como linha de base, usar GPU ou NPU quando disponíveis e vantajosas em benchmark e reverter automaticamente para CPU diante de falha ou indisponibilidade. | `functional` | `must` | `mvp` | `accepted` | `test` | plan.md §17, plan.md §7 | ADR-0009 | Mitiga fragmentação de drivers e falhas em aceleradores móveis. |
| `REQ-MOD-003` | Avaliação de runtimes candidatos considerando fim do NNAPI | A avaliação técnica do PoC deve comparar os runtimes candidatos (ONNX Runtime, LiteRT, ncnn e tract) contemplando delegates ativos no Android 15+ após a descontinuação do NNAPI. | `quality` | `must` | `poc` | `accepted` | `analysis` | plan-revised.md L4 | ADR-0009 | Documentar escolha recomendada e alternativas no ADR-0009. |
| `REQ-MOD-004` | Seleção de modelos baseada em benchmark em dispositivos físicos | A escolha de modelos comerciais definitivos para detecção, qualidade, embedding e PAD deve ser justificada por benchmarks reproduzíveis executados em dispositivos físicos das faixas alvo. | `quality` | `must` | `poc` | `accepted` | `bench` | plan.md §16, plan.md §7 | ADR-0008 | Somente modelos pré-aprovados na auditoria de licença entram em benchmark. |
| `REQ-MOD-005` | Uso de modelos pré-treinados licenciáveis até o MVP | Até a entrega do MVP, o SDK deve utilizar modelos existentes comercialmente compatíveis otimizados para dispositivos móveis, sem depender de treinamento de modelo próprio, verificável no inventário em `models/registry.toml`. | `constraint` | `must` | `mvp` | `accepted` | `inspection` | plan.md §1, plan.md §7 | ADR-0008 | Treinamento próprio só será avaliado após validação do MVP. |
| `REQ-MOD-006` | Proteção e entrega separada de pesos de modelos avançados | Antes de qualquer abertura pública do repositório, os pesos de modelos avançados comerciais devem possuir mecanismo definido em ADR e implementado para entrega separada ou cifra em repouso, verificável no empacotamento e carregador de modelos. | `security` | `must` | `alpha` | `accepted` | `inspection` | plan-revised.md A4, plan-revised.md L5, plan.md §14, plan.md §6 | ADR-0008 | Evita extração trivial de modelos comerciais em repositório aberto. |
| `REQ-MOD-007` | Verificação de integridade de modelos na inicialização | O carregador de modelos deve validar o digest criptográfico esperado dos arquivos de modelo antes de carregá-los para execução. | `security` | `must` | `alpha` | `accepted` | `test` | plan.md §6 | ADR-0008 | Detecta adulteração local dos arquivos de pesos. |

### Área `OFF` (6)

| ID | Título | Declaração | Tipo | Prioridade | Fase | Status | Verificação | Fontes | ADRs | Notas |
|---|---|---|---|---|---|---|---|---|---|---|
| `REQ-OFF-001` | Níveis explícitos de assurance no resultado de verificação | O resultado da verificação deve declarar explicitamente o nível de assurance obtido entre `offline_unattested`, `offline_attested` e `online`. | `security` | `must` | `alpha` | `accepted` | `test` | plan-revised.md A4, plan-revised.md P3, plan.md §10 | ADR-0003 | Permite que a política do integrador diferencie garantia por contexto. |
| `REQ-OFF-002` | Vinculação não forjável do resultado offline a chave de hardware | O SDK deve oferecer modo opcional que vincula o sucesso da verificação 1:1 à liberação de operação criptográfica protegida por hardware (Keystore/Secure Enclave) em vez de retornar apenas booleano ao aplicativo. | `security` | `should` | `alpha` | `accepted` | `test` | plan-revised.md P3 | ADR-0003 | Eleva o custo de bypass por hooking em fluxos offline. |
| `REQ-OFF-003` | Payload offline assinado com sessão, timestamp e nonce | O resultado offline deve incluir assinatura digital sobre estrutura versionada contendo identificador de sessão, timestamp, nonce contra replay e evidências técnicas permitidas. | `security` | `must` | `alpha` | `accepted` | `test` | plan.md §10, plan.md §11 | ADR-0003 | Mitiga reutilização de provas capturadas anteriormente. |
| `REQ-OFF-004` | Especificação de validade temporal e chaves do resultado offline | Antes do uso em produção crítica, protocolo versionado deve definir janelas de validade temporal, limitações de relógio local não confiável e gestão/verificação das chaves de assinatura offline. | `security` | `must` | `alpha` | `accepted` | `analysis` | plan-revised.md P3, plan.md §10, plan.md §16 | ADR-0003 | Timestamp local isolado não garante horário confiável. |
| `REQ-OFF-005` | Declaração explícita de garantia baixa em modo offline sem atestação | A documentação técnica e de segurança do SDK em `docs/` deve declarar explicitamente que `offline_unattested` possui garantia baixa contra hooking e root em dispositivo do atacante, verificável por inspeção documental. | `compliance` | `must` | `alpha` | `accepted` | `inspection` | plan-revised.md P3 | ADR-0003 | Alinhado ao princípio de transparência nas limitações. |
| `REQ-OFF-006` | Atestação de dispositivo opcional controlada por política | O SDK deve integrar atestação nativa de dispositivo como módulo opcional, exigida ou dispensada dinamicamente pela política de risco configurada. | `security` | `should` | `alpha` | `accepted` | `test` | plan.md §10, plan.md §16, plan.md §6 | ADR-0003 | Principalmente integrada ao backend ou à verificação atestada. |

### Área `PLT` (9)

| ID | Título | Declaração | Tipo | Prioridade | Fase | Status | Verificação | Fontes | ADRs | Notas |
|---|---|---|---|---|---|---|---|---|---|---|
| `REQ-PLT-001` | Core compartilhado em Rust para processamento biométrico | O processamento de qualidade facial, extração de características, comparação 1:1 e política de liveness deve ser implementado no core compartilhado em Rust (`vultus-core`) reutilizado por todas as plataformas. | `functional` | `must` | `poc` | `accepted` | `test` | plan.md §1, plan.md §18, plan.md §3 | ADR-0002 | Elimina divergência de regras biométricas entre Android, iOS e bindings. |
| `REQ-PLT-002` | Validação piloto completa em Android físico no PoC e MVP | O fluxo ponta a ponta (captura CameraX → core Rust → enrollment e verificação 1:1) deve ser validado primeiro em dispositivo físico Android como plataforma piloto do PoC e MVP. | `functional` | `must` | `poc` | `accepted` | `demo` | plan.md §15, plan.md §4 | - | Reduz complexidade inicial antes de expandir para iOS e frameworks híbridos. |
| `REQ-PLT-003` | Matriz mínima de compatibilidade de SO, ABIs e hardware | Durante o PoC, uma matriz publicada em `docs/` deve definir versões mínimas suportadas de Android e iOS, ABIs alvo e requisitos mínimos de hardware equilibrando alcance e segurança, verificável por inspeção documental. | `constraint` | `must` | `poc` | `accepted` | `inspection` | plan.md §16, plan.md §4 | ADR-0006, ADR-0009 | Versões de SO e ABIs ficam separadas da classificação de hardware de targets.toml. |
| `REQ-PLT-004` | Spike mínimo de compilação e inferência iOS no PoC | Na fase PoC, o projeto deve executar spike mínimo em iOS compilando o core Rust e executando inferência de um modelo em alvo Apple (sem interface gráfica completa). | `functional` | `must` | `poc` | `accepted` | `demo` | plan-revised.md A3, plan-revised.md L3 | ADR-0009 | Valida portabilidade do core e runtime cedo antes do Beta. |
| `REQ-PLT-005` | Definição da abordagem de FFI no PoC | Durante o PoC, o projeto deve comparar UniFFI e C ABI manual em protótipo funcional e registrar a escolha arquitetural para os bindings nativos no ADR-0009, verificável por inspeção do ADR atualizado. | `quality` | `must` | `poc` | `accepted` | `inspection` | plan-revised.md A3, plan-revised.md L4 | ADR-0009 | Considera ergonomia Kotlin/Swift e custo zero-copy de buffers de frame. |
| `REQ-PLT-006` | Pacote React Native reutilizando módulos nativos | Até a fase Beta, o SDK deve disponibilizar pacote npm para React Native que reutilize as integrações nativas Android/iOS e o core Rust. | `functional` | `must` | `beta` | `accepted` | `test` | plan.md §15, plan.md §3, plan.md §4 | - | Mantém paridade funcional com os bindings nativos. |
| `REQ-PLT-007` | Pacote Flutter reutilizando módulos nativos | Até a fase Beta, o SDK deve disponibilizar pacote pub.dev para Flutter que reutilize as integrações nativas Android/iOS e o core Rust. | `functional` | `must` | `beta` | `accepted` | `test` | plan.md §15, plan.md §3, plan.md §4 | - | Mantém paridade funcional com os bindings nativos. |
| `REQ-PLT-008` | Pacote Expo com Config Plugin | Até a fase Beta, o SDK deve disponibilizar pacote npm e Config Plugin para Expo compatível com development builds reutilizando o módulo nativo. | `functional` | `must` | `beta` | `accepted` | `test` | plan.md §15, plan.md §3, plan.md §4 | - | Permite configuração automatizada de permissões de câmera e código nativo. |
| `REQ-PLT-009` | Empacotamento oficial para Android (Maven) e iOS (SPM/XCFramework) | Até a conclusão da fase Beta, os scripts de build e distribuição devem gerar artefatos validados para publicação via Maven (Android Kotlin/Java) e Swift Package Manager / XCFramework (iOS Swift), verificável por inspeção dos workflows e artefatos de empacotamento. | `functional` | `must` | `beta` | `accepted` | `inspection` | plan.md §15, plan.md §4 | - | Canais oficiais definidos em plan.md §4. |

### Área `POL` (5)

| ID | Título | Declaração | Tipo | Prioridade | Fase | Status | Verificação | Fontes | ADRs | Notas |
|---|---|---|---|---|---|---|---|---|---|---|
| `REQ-POL-001` | Separação entre score de similaridade e decisão de autenticação | A API do core deve manter o score de similaridade facial separado da decisão final de autenticação, impedindo que a similaridade isolada determine aprovação. | `security` | `must` | `alpha` | `accepted` | `test` | plan.md §18, plan.md §5, plan.md §8 | - | Invariante arquitetural contra bypass por alto score com falha de PAD. |
| `REQ-POL-002` | Combinação configurável dos quatro sinais independentes | O motor de política deve combinar os scores independentes de qualidade, similaridade facial, liveness e risco do dispositivo conforme critérios configuráveis de aprovação e rejeição. | `functional` | `must` | `alpha` | `accepted` | `test` | plan.md §8 | - | Regras explícitas e auditáveis na camada de política. |
| `REQ-POL-003` | Tratamento configurável de resultados inconclusivos | Quando os sinais avaliados resultarem em estado inconclusivo, a camada de política deve aplicar a ação configurada entre nova tentativa, etapa adicional ou rejeição. | `functional` | `must` | `alpha` | `accepted` | `test` | plan.md §6, plan.md §8 | - | Respeita o limite global de tentativas configurado. |
| `REQ-POL-004` | Calibração empírica obrigatória de thresholds | Os thresholds padrão de qualidade, similaridade e PAD só podem ser publicados como definitivos após calibração empírica documentada em datasets com licença validada e análise de risco. | `quality` | `must` | `alpha` | `accepted` | `eval` | plan.md §16, plan.md §8 | ADR-0007 | Proíbe valores mágicos sem evidência de FAR/FRR e APCER/BPCER. |
| `REQ-POL-005` | Registro da versão de política aplicada no resultado | Todo resultado de decisão emitido pelo core deve registrar o identificador e a versão da política utilizada na avaliação. | `quality` | `must` | `alpha` | `accepted` | `test` | plan.md §12, plan.md §8 | - | Necessário para auditoria e reprodutibilidade. |

### Área `PRF` (6)

| ID | Título | Declaração | Tipo | Prioridade | Fase | Status | Verificação | Fontes | ADRs | Notas |
|---|---|---|---|---|---|---|---|---|---|---|
| `REQ-PRF-001` | Metas de latência por estágio e faixa de dispositivo | O SDK deve ser medido e cumprir metas de latência `p50/p95/p99` diferenciadas por faixa (`low`, `mid`, `high`) para os estágios `cold_start`, `time_to_accepted_capture` e `frame_to_decision` especificadas em `docs/requirements/targets.toml`. | `performance` | `must` | `poc` | `accepted` | `bench` | plan-revised.md P5, plan.md §12, plan.md §16 | ADR-0006 | Substitui a meta única ambígua de 1.000 ms por estágios e faixas explícitas. |
| `REQ-PRF-002` | Meta separada para desafio ativo fora do limite de 1 segundo | O estágio `active_challenge` deve possuir meta própria em `docs/requirements/targets.toml` desvinculada do teto preliminar de 1.000 ms, pois envolve interação humana de vários segundos. | `performance` | `must` | `poc` | `accepted` | `bench` | plan-revised.md P5 | ADR-0006 | Corrige incompatibilidade apontada na revisão P5. |
| `REQ-PRF-003` | Instrumentação separada de conversão de frames e subcomponentes de inferência | Os benchmarks do PoC devem medir e reportar separadamente latência `p50/p95/p99` dos componentes `frame_convert` (YUV→RGB e rotação), `detect`, `quality`, `embed` e `pad_passive` por faixa de dispositivo em `docs/requirements/targets.toml`. | `performance` | `must` | `poc` | `accepted` | `bench` | plan-revised.md L7, plan-revised.md P5, plan.md §12, plan.md §16 | ADR-0006 | Conversão/rotação entre CameraX e Rust costuma dominar em aparelhos fracos. |
| `REQ-PRF-004` | Orçamento de pico de memória RSS por faixa de dispositivo | O pico de memória RSS durante inicialização e inferência deve respeitar os limites registrados por estágio e faixa em `docs/requirements/targets.toml`, usando 150 MB como premissa provisória pendente do ADR-0006. | `performance` | `must` | `poc` | `accepted` | `bench` | plan-revised.md P5, plan.md §12, plan.md §16 | ADR-0006 | Dispositivos concretos de referência dependem da decisão D4. |
| `REQ-PRF-005` | Orçamento de tamanho por componente distinguindo download e instalado | O tamanho dos artefatos do SDK deve ser medido e orçado em `docs/requirements/targets.toml` separando core por ABI, cada modelo e bindings (download vs. instalado) a partir da premissa preliminar de 30 MB. | `performance` | `must` | `poc` | `accepted` | `bench` | plan-revised.md P5, plan.md §12, plan.md §16 | ADR-0006 | Base direta para o orçamento automatizado em T06. |
| `REQ-PRF-006` | Medição de consumo de bateria e comportamento frio vs. quente | A suíte de benchmark até a fase Beta deve medir consumo de energia/bateria por sessão e comparar latências entre inicialização a frio (`cold_start`) e execuções aquecidas. | `performance` | `should` | `beta` | `accepted` | `bench` | plan.md §12 | ADR-0006 | Monitora impacto térmico e energético em sessões consecutivas. |

### Área `PRV` (8)

| ID | Título | Declaração | Tipo | Prioridade | Fase | Status | Verificação | Fontes | ADRs | Notas |
|---|---|---|---|---|---|---|---|---|---|---|
| `REQ-PRV-001` | Ausência de telemetria ativa por padrão | O SDK não deve transmitir telemetria, métricas operacionais ou eventos para servidores externos por padrão; qualquer envio deve depender de habilitação explícita (opt-in) pelo integrador, verificável por inspeção da configuração padrão e módulo de rede. | `privacy` | `must` | `mvp` | `accepted` | `inspection` | plan-revised.md L6, plan.md §11 | ADR-0004 | Garante comportamento 100% offline sem tráfego oculto. |
| `REQ-PRV-002` | Telemetria opt-in estritamente sem dados biométricos | Quando habilitada por opt-in, a telemetria operacional nunca deve incluir imagens faciais, frames, embeddings ou templates biométricos, verificável por inspeção do schema de eventos em `docs/` e testes de serialização. | `privacy` | `must` | `alpha` | `accepted` | `inspection` | plan-revised.md L6 | ADR-0004 | Restringe telemetria apenas a métricas técnicas agregadas. |
| `REQ-PRV-003` | Minimização de dados biométricos desde o desenho | As estruturas persistidas e transmitidas pelo SDK devem conter apenas os atributos mínimos necessários ao fluxo configurado pelo integrador, verificável por inspeção dos schemas de template e resultado em `crates/`. | `privacy` | `must` | `mvp` | `accepted` | `inspection` | plan.md §11, plan.md §18 | ADR-0005 | Princípio de Privacy by Design. |
| `REQ-PRV-004` | Proibição de dados biométricos brutos em logs | Os logs operacionais emitidos pelo core Rust, bindings nativos e backend não devem registrar imagens faciais, frames ou vetores de embedding. | `privacy` | `must` | `mvp` | `accepted` | `test` | plan.md §11 | ADR-0004 | Verificável por suíte automatizada de captura de logs durante fluxos de teste. |
| `REQ-PRV-005` | Retenção configurável de templates e registros de auditoria | A camada de armazenamento local e o backend devem permitir configurar prazos de retenção e executar expurgo de templates e logs expirados conforme política do integrador. | `privacy` | `must` | `alpha` | `accepted` | `test` | plan.md §11, plan.md §16, plan.md §17 | - | Suporta limitação do armazenamento prevista na LGPD. |
| `REQ-PRV-006` | Suporte técnico aos direitos dos titulares sob LGPD | O SDK e o backend devem expor operações rastreáveis de consulta de metadados, atualização, exclusão de templates e revogação de dispositivos para viabilizar o atendimento aos direitos dos titulares previstos na LGPD. | `compliance` | `must` | `alpha` | `accepted` | `test` | plan.md §11 | - | Fornece capacidade técnica ao controlador dos dados. |
| `REQ-PRV-007` | Neutralidade de base legal sem presumir consentimento único | Os fluxos, códigos de configuração e textos padrão do SDK não devem presumir consentimento como única base legal possível na LGPD, permitindo customização pelo integrador conforme análise jurídica aplicável, verificável por inspeção dos templates de UI e documentação. | `compliance` | `must` | `mvp` | `accepted` | `inspection` | plan.md §11 | - | Permite uso sob prevenção à fraude, execução contratual ou outra base aplicável. |
| `REQ-PRV-008` | Formalização jurídica de papéis, base legal, retenção e RIPD | Antes do lançamento em Beta, documentação jurídica e de privacidade publicada em `docs/` deve formalizar papéis de controlador/operador, matriz de bases legais, prazos recomendados de retenção e avaliação de necessidade de RIPD, verificável por inspeção documental. | `compliance` | `must` | `beta` | `proposed` | `inspection` | plan.md §11, plan.md §16 | - | Depende de revisão jurídica dedicada (tema LGPD §16). |

### Área `QA` (11)

| ID | Título | Declaração | Tipo | Prioridade | Fase | Status | Verificação | Fontes | ADRs | Notas |
|---|---|---|---|---|---|---|---|---|---|---|
| `REQ-QA-001` | Avaliação biométrica com métricas FAR, FRR e EER | A suíte de avaliação deve calcular e reportar FAR, FRR e EER para a verificação facial 1:1. | `quality` | `must` | `mvp` | `accepted` | `eval` | plan.md §1, plan.md §12 | - | Permite comparar modelos e calibrar thresholds. |
| `REQ-QA-002` | Avaliação antifraude com métricas APCER, BPCER e ACER | A suíte de avaliação antifraude deve calcular e reportar APCER, BPCER e ACER por espécie de ataque de apresentação. | `quality` | `must` | `alpha` | `accepted` | `eval` | plan.md §1, plan.md §12 | - | Avalia eficácia real do PAD sem declarações absolutas. |
| `REQ-QA-003` | Medição de taxas de falha de aquisição e cadastro (FTA e FTE) | Os relatórios de avaliação biométrica devem medir e reportar Failure to Acquire (FTA) e Failure to Enroll (FTE) em conjuntos de captura controlados e em campo. | `quality` | `must` | `alpha` | `accepted` | `eval` | plan-revised.md L2 | ADR-0007 | Captura impacto prático do gate de qualidade na usabilidade. |
| `REQ-QA-004` | Desagregação demográfica de métricas biométricas (fairness) | Antes da versão 1.0, a avaliação biométrica deve reportar FAR, FRR, FTA e FTE desagregados por grupos demográficos representativos do público brasileiro. | `quality` | `must` | `beta` | `accepted` | `eval` | plan-revised.md L2 | ADR-0007 | Detecta disparidades por tom de pele, faixa etária e gênero. |
| `REQ-QA-005` | Adoção das normas ISO/IEC 30107-3, 19795, 29794-5 e CEN/TS 18099 | Os protocolos e relatórios de avaliação de qualidade facial, biometria, PAD e ataques de injeção em `docs/` e `bench/` devem referenciar explicitamente ISO/IEC 29794-5, ISO/IEC 19795, ISO/IEC 30107-3 e CEN/TS 18099, verificável por inspeção documental. | `quality` | `must` | `poc` | `accepted` | `inspection` | plan-revised.md L1 | ADR-0007 | Estabelece vocabulário técnico comum e rigor metodológico. |
| `REQ-QA-006` | Metadados completos de reprodutibilidade em relatórios de benchmark | Todo relatório emitido pela suíte de testes e benchmarks deve registrar dataset, modelo de dispositivo, versão dos modelos, configuração aplicada e condições de execução. | `quality` | `must` | `poc` | `accepted` | `test` | plan.md §12, plan.md §18 | - | Garante comparabilidade histórica entre execuções. |
| `REQ-QA-007` | Regressão automatizada de desempenho e qualidade por mudança de modelo ou runtime | Toda alteração em modelo, pesos ou runtime de inferência deve disparar testes automatizados de regressão verificando variação dentro das tolerâncias de latência, memória e acurácia. | `quality` | `must` | `beta` | `accepted` | `test` | plan.md §12, plan.md §13 | - | Impede degradação silenciosa entre releases. |
| `REQ-QA-008` | Registro de taxa de falhas operacionais em dispositivos físicos | A suíte de validação em dispositivos físicos deve medir e publicar a taxa de falhas operacionais por plataforma, modelo de aparelho e versão de sistema antes da fase Beta. | `quality` | `must` | `beta` | `accepted` | `eval` | plan.md §12, plan.md §13 | - | Valida compatibilidade prática fora de emuladores. |
| `REQ-QA-009` | Alinhamento metodológico dos testes biométricos à ISO/IEC 19795 | Os protocolos de cálculo e reporte de FAR, FRR e EER da suíte de avaliação biométrica devem seguir metodologia alinhada à norma ISO/IEC 19795. | `quality` | `must` | `mvp` | `accepted` | `eval` | plan-revised.md L1 | ADR-0007 | Adiciona alinhamento normativo da revisão L1 sem alterar a obrigação base aceita em REQ-QA-001. |
| `REQ-QA-010` | Alinhamento metodológico da avaliação PAD à ISO/IEC 30107-3 | Os protocolos de cálculo e reporte de APCER, BPCER e ACER da suíte antifraude devem seguir metodologia alinhada à norma ISO/IEC 30107-3. | `quality` | `must` | `alpha` | `accepted` | `eval` | plan-revised.md L1 | ADR-0007 | Adiciona alinhamento normativo da revisão L1 sem alterar a obrigação base aceita em REQ-QA-002 e REQ-LIV-004. |
| `REQ-QA-011` | Alinhamento dos cenários de ataque de injeção à CEN/TS 18099 | Os cenários de teste de câmera virtual, injeção de frames e manipulação do pipeline de captura devem seguir especificação alinhada à norma CEN/TS 18099. | `quality` | `must` | `alpha` | `accepted` | `eval` | plan-revised.md L1 | ADR-0007 | Adiciona alinhamento normativo da revisão L1 complementar a REQ-LIV-005. |

### Área `REL` (5)

| ID | Título | Declaração | Tipo | Prioridade | Fase | Status | Verificação | Fontes | ADRs | Notas |
|---|---|---|---|---|---|---|---|---|---|---|
| `REQ-REL-001` | Monorepo no PoC com separação reavaliada na transição MVP/Alpha | Durante o PoC, todo código e documentação residem no monorepo único conforme `ADR-0002`, reavaliando a separação em repositórios dedicados quando os contratos públicos estabilizarem, verificável pela estrutura do workspace. | `constraint` | `must` | `poc` | `accepted` | `inspection` | plan.md §13 | ADR-0002 | Substitui criação imediata de múltiplos repositórios durante o PoC. |
| `REQ-REL-002` | Pipeline de CI em GitHub Actions | O projeto deve executar automaticamente em GitHub Actions os gates de formatação, policy, documentação, lint, testes unitários/integração e auditoria de dependências. | `quality` | `must` | `poc` | `accepted` | `test` | plan.md §13 | - | Definido em `.github/workflows/ci.yml` via `cargo xtask ci`. |
| `REQ-REL-003` | Versionamento semântico e changelog nas releases | Toda release pública do SDK deve seguir Semantic Versioning (SemVer) com registro das alterações em `CHANGELOG.md` e suíte de testes aprovada, verificável por inspeção da tag, changelog e histórico do CI. | `quality` | `must` | `v1` | `accepted` | `inspection` | plan.md §13, plan.md §15 | - | Padroniza evolução de contratos públicos. |
| `REQ-REL-004` | Matriz de compatibilidade entre versões de core, bindings e modelos | Cada release deve publicar matriz de compatibilidade indicando versões suportadas entre core Rust, bindings por plataforma e versões de modelos/templates, verificável em `docs/` e notas de release. | `quality` | `must` | `v1` | `accepted` | `inspection` | plan.md §13, plan.md §15 | ADR-0005 | Previne falhas de integração por desalinhamento entre core e bindings. |
| `REQ-REL-005` | Controles de segurança de release (SBOM, assinatura e proveniência) | Antes da versão 1.0, o pipeline automatizado de release deve gerar SBOM dos artefatos publicados, assinatura criptográfica e atestado de proveniência verificável na saída do workflow. | `security` | `must` | `v1` | `proposed` | `inspection` | plan.md §13, plan.md §16 | - | Endereça segurança da cadeia de suprimentos para distribuição oficial. |

### Área `SEC` (7)

| ID | Título | Declaração | Tipo | Prioridade | Fase | Status | Verificação | Fontes | ADRs | Notas |
|---|---|---|---|---|---|---|---|---|---|---|
| `REQ-SEC-001` | Defesa em camadas sem dependência de controle único | A arquitetura de segurança e antifraude deve combinar controles de captura, liveness, risco de dispositivo, criptografia e política sem depender de um único ponto de verificação para decisões de alto risco. | `security` | `must` | `alpha` | `accepted` | `analysis` | plan.md §1, plan.md §17, plan.md §18 | ADR-0003 | Princípio estrutural de engenharia. |
| `REQ-SEC-002` | Gestão, rotação e revogação de chaves criptográficas | O sistema deve implementar ciclo de vida completo de chaves criptográficas (geração, rotação versionada e revogação) para cifra de templates, sincronização e assinatura de resultados. | `security` | `must` | `alpha` | `accepted` | `test` | plan.md §11, plan.md §9 | ADR-0003, ADR-0005 | Especificado no desenho criptográfico. |
| `REQ-SEC-003` | Entrega de threat model e desenho criptográfico até início do MVP | O threat model e o desenho criptográfico do Vultus devem ser concluídos como entregas bloqueadoras até o início do MVP, pois definem o formato de template, proteção de pesos e contrato offline. | `security` | `must` | `poc` | `accepted` | `analysis` | plan-revised.md A1, plan.md §16 | ADR-0003, ADR-0005 | Ajuste de roadmap A1: deixa de ser trabalho paralelo opcional. |
| `REQ-SEC-004` | Controle de acesso e segregação de responsabilidades | Os serviços e operações administrativas do backend devem aplicar controle de acesso baseado em escopo e segregação entre gestão de chaves, operação de políticas e leitura de auditoria. | `security` | `must` | `alpha` | `accepted` | `test` | plan.md §11 | - | Minimiza impacto de comprometimento de credencial única. |
| `REQ-SEC-005` | Auditoria contínua de vulnerabilidades em dependências | O pipeline de CI deve executar verificação automática de advisories, fontes e licenças de dependências (`cargo deny`) em cada build. | `security` | `must` | `poc` | `accepted` | `test` | plan.md §11, plan.md §13 | ADR-0001 | Já operacionalizado em `cargo xtask ci` (gate `deny`). |
| `REQ-SEC-006` | Avaliação de vetores de hooking e adulteração de binário | Os testes de segurança da fase Beta devem avaliar e documentar contramedidas e limites residuais contra hooking em runtime (ex.: Frida) e adulteração do binário do SDK. | `security` | `must` | `beta` | `accepted` | `analysis` | plan-revised.md P3, plan.md §6 | ADR-0003 | Limitações remanescentes devem ser publicadas antes da 1.0. |
| `REQ-SEC-007` | Criptografia autenticada em trânsito via TLS | Toda comunicação de rede entre o SDK e o backend de referência deve exigir canal TLS autenticado, rejeitando conexões em texto claro. | `security` | `must` | `alpha` | `accepted` | `test` | plan.md §11, plan.md §6, plan.md §9 | - | Mitiga interceptação de comunicação e templates em trânsito. |

### Área `TPL` (5)

| ID | Título | Declaração | Tipo | Prioridade | Fase | Status | Verificação | Fontes | ADRs | Notas |
|---|---|---|---|---|---|---|---|---|---|---|
| `REQ-TPL-001` | Camada de armazenamento de templates abstrata | O core deve abstrair o repositório de templates por interface configurável permitindo persistência local padrão ou implementação fornecida pelo integrador. | `functional` | `must` | `mvp` | `accepted` | `test` | plan.md §9 | - | Desacopla representação criptografada do meio físico de armazenamento. |
| `REQ-TPL-002` | Criptografia autenticada de templates em repouso | Templates biométricos persistidos no armazenamento local ou no backend devem ser cifrados com cifra autenticada segundo o desenho criptográfico especificado. | `security` | `must` | `alpha` | `accepted` | `test` | plan.md §11, plan.md §17, plan.md §9 | ADR-0005 | Protege templates contra extração direta de armazenamento. |
| `REQ-TPL-003` | Especificação de proteção de chaves em Keystore e enclave Apple | O desenho criptográfico deve especificar o uso de Android Keystore e Apple Keychain/Secure Enclave para proteção das chaves dos templates, tratando explicitamente limites de aparelhos sem suporte forte de hardware. | `security` | `must` | `poc` | `accepted` | `analysis` | plan.md §16, plan.md §9 | ADR-0003, ADR-0005 | Keystore protege chaves, não o template automaticamente. |
| `REQ-TPL-004` | Versionamento de template por modelo extrator | O formato versionado de template deve armazenar identificador e versão do modelo extrator, recusando comparação direta contra embeddings gerados por modelo ou versão incompatível. | `functional` | `must` | `poc` | `accepted` | `test` | plan-revised.md A4, plan-revised.md P4, plan.md §11 | ADR-0005 | Impede mistura silenciosa de embeddings incompatíveis. |
| `REQ-TPL-005` | Definição sobre descarte ou retenção cifrada da selfie original (D2) | A decisão D2 sobre descartar imediatamente a selfie original após extração do template ou permitir retenção cifrada para reextração deve estar registrada no `ADR-0005` antes da fase MVP, verificável por inspeção de `docs/adr/0005-*.md`. | `privacy` | `must` | `poc` | `accepted` | `inspection` | plan-revised.md P4, plan.md §11, plan.md §16 | ADR-0005 | Padrão recomendado no ADR-0005 é descarte imediato por minimização LGPD. |

### Área `VER` (5)

| ID | Título | Declaração | Tipo | Prioridade | Fase | Status | Verificação | Fontes | ADRs | Notas |
|---|---|---|---|---|---|---|---|---|---|---|
| `REQ-VER-001` | Verificação facial 1:1 offline | O SDK deve executar a verificação facial 1:1 comparando a captura atual contra o template associado a uma identidade sem depender de backend. | `functional` | `must` | `mvp` | `accepted` | `test` | plan.md §1, plan.md §18, plan.md §2, plan.md §3, plan.md §5 | - | Requisito central do fluxo 1:1 offline-first. |
| `REQ-VER-002` | Localização do template pelo identificador na verificação | O fluxo de verificação 1:1 deve receber ou resolver o identificador do usuário para recuperar os templates correspondentes na camada de armazenamento. | `functional` | `must` | `mvp` | `accepted` | `test` | plan.md §5 | - | Compatível com identificador externo ou interno. |
| `REQ-VER-003` | Avaliação separada dos sinais na verificação 1:1 | Durante a verificação 1:1, o core deve avaliar de forma independente qualidade facial, liveness, similaridade e risco do dispositivo antes da decisão final. | `functional` | `must` | `alpha` | `accepted` | `test` | plan.md §18, plan.md §5, plan.md §8 | - | Evita acoplamento opaco entre inferências distintas. |
| `REQ-VER-004` | Retorno estruturado com evidências técnicas permitidas | A verificação 1:1 deve retornar estrutura tipada contendo decisão, nível de assurance, metadados da sessão e somente as evidências técnicas autorizadas pela política de privacidade. | `functional` | `must` | `alpha` | `accepted` | `test` | plan.md §10, plan.md §5 | ADR-0003 | Estrutura evolui do MVP para o Alpha com evidências e assinatura. |
| `REQ-VER-005` | Exclusão de identificação facial 1:N no escopo 1.0 | As APIs públicas do core Rust e bindings até a versão 1.0 não devem expor busca ou identificação biométrica 1:N, verificável por inspeção das interfaces públicas em `crates/` e bindings. | `constraint` | `must` | `v1` | `accepted` | `inspection` | plan.md §1 | - | Escopo inicial estritamente 1:1. |

## 3. Metas de performance e tamanho (`targets.toml`)

### Faixas de aparelho

| Faixa | Critério de hardware | Aparelhos de referência |
|---|---|---|
| `low` | Entrada: SoC quad-core ARMv7/ARMv8 de baixo custo (<= 2,0 GHz), <= 3 GB RAM, sem NPU dedicada (hardware >= 2019). | TBD |
| `mid` | Intermediário: SoC octa-core ARM64 intermediário, 4–6 GB RAM, GPU móvel padrão com ou sem NPU básica (hardware >= 2021). | TBD |
| `high` | Topo de linha: SoC flagship ARM64 multicore moderno, >= 8 GB RAM, GPU/NPU dedicada de alta vazão (hardware >= 2022). | TBD |

### Latência e memória por estágio × faixa

| Estágio | Escopo | Faixa | Requisito | p50 (ms) | p95 (ms) | p99 (ms) | Pico RSS (MB) | Notas |
|---|---|---|---|---:|---:|---:|---:|---|
| `cold_start` | `end_to_end` | `low` | `REQ-PRF-001` | TBD | TBD | TBD | 150 | Latências TBD até medição no PoC; peak_rss_mb = 150 é premissa provisória global de plan.md §12 pendente de validação no ADR-0006. |
| `cold_start` | `end_to_end` | `mid` | `REQ-PRF-001` | TBD | TBD | TBD | 150 | Latências TBD até medição de carga de modelos no PoC; peak_rss_mb = 150 é premissa provisória global de plan.md §12 pendente de validação no ADR-0006. |
| `cold_start` | `end_to_end` | `high` | `REQ-PRF-001` | TBD | TBD | TBD | 150 | Latências TBD até medição no PoC; peak_rss_mb = 150 é premissa provisória global de plan.md §12 pendente de validação no ADR-0006. |
| `time_to_accepted_capture` | `end_to_end` | `low` | `REQ-PRF-001` | TBD | TBD | TBD | 150 | Depende de posicionamento do usuário e câmera (exclui desafio ativo); latências TBD até testes em campo e peak_rss_mb = 150 é premissa provisória pendente do ADR-0006. |
| `time_to_accepted_capture` | `end_to_end` | `mid` | `REQ-PRF-001` | TBD | TBD | TBD | 150 | Depende de posicionamento do usuário e câmera (exclui desafio ativo); latências TBD até testes em campo e peak_rss_mb = 150 é premissa provisória pendente do ADR-0006. |
| `time_to_accepted_capture` | `end_to_end` | `high` | `REQ-PRF-001` | TBD | TBD | TBD | 150 | Depende de posicionamento do usuário e câmera (exclui desafio ativo); latências TBD até testes em campo e peak_rss_mb = 150 é premissa provisória pendente do ADR-0006. |
| `frame_to_decision` | `end_to_end` | `low` | `REQ-PRF-001` | TBD | TBD | TBD | 150 | Latências p50/p95/p99 TBD até benchmark em hardware real no PoC (sem multiplicador inventado); peak_rss_mb = 150 é premissa provisória global de plan.md §12 pendente do ADR-0006. |
| `frame_to_decision` | `end_to_end` | `mid` | `REQ-PRF-001` | TBD | 1000 | TBD | 150 | p95_ms = 1000 e peak_rss_mb = 150 são uma premissa pendente do ADR-0006 (aplicando 1.000 ms / 150 MB de plan.md §12 como teto p95 pós-captura na faixa mid); p50/p99 TBD até medição no PoC. |
| `frame_to_decision` | `end_to_end` | `high` | `REQ-PRF-001` | TBD | TBD | TBD | 150 | Latências p50/p95/p99 TBD até benchmark em hardware real no PoC; peak_rss_mb = 150 é premissa provisória global de plan.md §12 pendente do ADR-0006. |
| `active_challenge` | `end_to_end` | `low` | `REQ-PRF-002` | TBD | TBD | TBD | 150 | Excluído da meta de 1.000 ms por envolver interação humana (plan-revised.md P5); latências TBD até avaliação de UX e peak_rss_mb = 150 é premissa provisória pendente do ADR-0006. |
| `active_challenge` | `end_to_end` | `mid` | `REQ-PRF-002` | TBD | TBD | TBD | 150 | Excluído da meta de 1.000 ms por envolver interação humana (plan-revised.md P5); latências TBD até avaliação de UX e peak_rss_mb = 150 é premissa provisória pendente do ADR-0006. |
| `active_challenge` | `end_to_end` | `high` | `REQ-PRF-002` | TBD | TBD | TBD | 150 | Excluído da meta de 1.000 ms por envolver interação humana (plan-revised.md P5); latências TBD até avaliação de UX e peak_rss_mb = 150 é premissa provisória pendente do ADR-0006. |
| `frame_convert` | `component` | `low` | `REQ-PRF-003` | TBD | TBD | TBD | TBD | Conversão YUV->RGB e rotação; parcela TBD até instrumentação no PoC (soma dos componentes deve caber no orçamento de frame_to_decision). |
| `frame_convert` | `component` | `mid` | `REQ-PRF-003` | TBD | TBD | TBD | TBD | Conversão YUV->RGB e rotação; parcela TBD até instrumentação no PoC (compõe o envelope frame_to_decision p95 = 1.000 ms). |
| `frame_convert` | `component` | `high` | `REQ-PRF-003` | TBD | TBD | TBD | TBD | Conversão YUV->RGB e rotação; parcela TBD até instrumentação no PoC. |
| `detect` | `component` | `low` | `REQ-PRF-003` | TBD | TBD | TBD | TBD | Detecção facial; valores TBD até seleção do modelo e benchmark no PoC. |
| `detect` | `component` | `mid` | `REQ-PRF-003` | TBD | TBD | TBD | TBD | Detecção facial; valores TBD até seleção do modelo e benchmark no PoC. |
| `detect` | `component` | `high` | `REQ-PRF-003` | TBD | TBD | TBD | TBD | Detecção facial; valores TBD até seleção do modelo e benchmark no PoC. |
| `quality` | `component` | `low` | `REQ-PRF-003` | TBD | TBD | TBD | TBD | Avaliação de qualidade facial; valores TBD até seleção do modelo/heurísticas e benchmark no PoC. |
| `quality` | `component` | `mid` | `REQ-PRF-003` | TBD | TBD | TBD | TBD | Avaliação de qualidade facial; valores TBD até seleção do modelo/heurísticas e benchmark no PoC. |
| `quality` | `component` | `high` | `REQ-PRF-003` | TBD | TBD | TBD | TBD | Avaliação de qualidade facial; valores TBD até seleção do modelo/heurísticas e benchmark no PoC. |
| `embed` | `component` | `low` | `REQ-PRF-003` | TBD | TBD | TBD | TBD | Extração de embedding facial; valores TBD até seleção do modelo comercial e benchmark no PoC. |
| `embed` | `component` | `mid` | `REQ-PRF-003` | TBD | TBD | TBD | TBD | Extração de embedding facial; valores TBD até seleção do modelo comercial e benchmark no PoC. |
| `embed` | `component` | `high` | `REQ-PRF-003` | TBD | TBD | TBD | TBD | Extração de embedding facial; valores TBD até seleção do modelo comercial e benchmark no PoC. |
| `pad_passive` | `component` | `low` | `REQ-PRF-003` | TBD | TBD | TBD | TBD | Liveness passivo (PAD); valores TBD até seleção do modelo comercial e benchmark no PoC. |
| `pad_passive` | `component` | `mid` | `REQ-PRF-003` | TBD | TBD | TBD | TBD | Liveness passivo (PAD); valores TBD até seleção do modelo comercial e benchmark no PoC. |
| `pad_passive` | `component` | `high` | `REQ-PRF-003` | TBD | TBD | TBD | TBD | Liveness passivo (PAD); valores TBD até seleção do modelo comercial e benchmark no PoC. |

### Orçamento de tamanho por componente

| Componente | Categoria | ABI | Requisito | Download (MB) | Instalado (MB) | Notas |
|---|---|---|---|---:|---:|---|
| `sdk_download_envelope` | `total` | `single-abi` | `REQ-PRF-005` | 30 | TBD | download_mb = 30 é premissa provisória de plan.md §12 pendente do ADR-0006 aplicada a um pacote single-ABI (core + modelos + bindings); installed_mb TBD até medição de descompressão. |
| `core_android_arm64_v8a` | `core` | `arm64-v8a` | `REQ-PRF-005` | 5.62 | 15.48 | Medido na T08 em vultus-sdk-release.aar (rustc 1.100.1, NDK 27.2.12479018, lto=fat, panic=abort, strip=symbols, 16KB page align): 5 611 798 B compactado (5.35 MiB) / 15 462 312 B descompactado (14.75 MiB); orçamento aplica margem ceil_kib(baseline * 1.05) conforme T06. |
| `core_android_armeabi_v7a` | `core` | `armeabi-v7a` | `REQ-PRF-005` | 4.65 | 9.27 | Medido na T08 em vultus-sdk-release.aar (rustc 1.100.1, NDK 27.2.12479018, lto=fat, panic=abort, strip=symbols): 4 642 689 B compactado (4.43 MiB) / 9 254 316 B descompactado (8.83 MiB); orçamento aplica margem ceil_kib(baseline * 1.05) conforme T06. |
| `core_ios_arm64` | `core` | `arm64` | `REQ-PRF-005` | TBD | TBD | Parcela do core Rust + runtime em XCFramework arm64; TBD até spike iOS no PoC. |
| `model_detect` | `model` | `all` | `REQ-PRF-005` | TBD | TBD | Peso do modelo de detecção facial; TBD até seleção com licença verde no PoC. |
| `model_embed` | `model` | `all` | `REQ-PRF-005` | TBD | TBD | Peso do modelo de embedding facial; TBD até seleção com licença verde no PoC. |
| `model_pad_passive` | `model` | `all` | `REQ-PRF-005` | TBD | TBD | Peso do modelo de PAD passivo; TBD até seleção com licença verde no PoC. |
| `model_quality` | `model` | `all` | `REQ-PRF-005` | TBD | TBD | Peso do modelo de qualidade facial (se neural); TBD até seleção no PoC. |
| `bindings_android` | `bindings` | `all` | `REQ-PRF-005` | 0.03 | 0.03 | Medido na T08 (classes.jar + AndroidManifest.xml + metadados Kotlin/JNI sem CameraX/UI): 20 107 B compactado / 21 969 B descompactado (~0.02 MiB); teto provisório 0.03 MiB antes da T09 (CameraX/UI). |
| `bindings_hybrid` | `bindings` | `all` | `REQ-PRF-005` | TBD | TBD | Wrappers React Native, Flutter e Expo; TBD até fase Beta. |
| `bindings_ios` | `bindings` | `arm64` | `REQ-PRF-005` | TBD | TBD | Camada Swift e AVFoundation; TBD até spike iOS/Beta. |

## 4. Matriz de cobertura (`coverage.toml`)

| Fonte | Coberto por |
|---|---|
| plan.md §16 Atestação | ADR-0003, REQ-LIV-008, REQ-OFF-006 |
| plan.md §16 Backend | REQ-BCK-001, REQ-BCK-006 |
| plan.md §16 Compatibilidade | ADR-0006, ADR-0009, REQ-PLT-003 |
| plan.md §16 Criptografia | ADR-0003, ADR-0005, REQ-SEC-002, REQ-SEC-003, REQ-TPL-002, REQ-TPL-003 |
| plan.md §16 Enrollment | ADR-0005, REQ-ENR-003, REQ-ENR-005, REQ-ENR-006 |
| plan.md §16 LGPD | ADR-0004, ADR-0005, REQ-PRV-001, REQ-PRV-006, REQ-PRV-007, REQ-PRV-008, REQ-TPL-005 |
| plan.md §16 Licença | ADR-0001, ADR-0008, REQ-LEG-001, REQ-LEG-002, REQ-LEG-003 |
| plan.md §16 Memória | ADR-0006, REQ-PRF-004 |
| plan.md §16 Modelos | ADR-0008, ADR-0009, REQ-MOD-001, REQ-MOD-003, REQ-MOD-004 |
| plan.md §16 Performance | ADR-0006, REQ-PRF-001, REQ-PRF-002, REQ-PRF-003 |
| plan.md §16 Resultado offline | ADR-0003, REQ-OFF-001, REQ-OFF-002, REQ-OFF-003, REQ-OFF-004 |
| plan.md §16 Segurança de release | REQ-REL-005 |
| plan.md §16 Tamanho | ADR-0006, REQ-PRF-005 |
| plan.md §16 Thresholds | ADR-0007, REQ-POL-004, REQ-QA-001, REQ-QA-002 |
| plan.md §16 UX | REQ-CAP-009, REQ-CAP-010 |
| plan.md §17 R1 Desempenho variável por dispositivo | ADR-0006, REQ-MOD-002, REQ-PRF-001, REQ-PRF-004, REQ-QA-008 |
| plan.md §17 R2 Falsas aceitações ou rejeições | ADR-0007, REQ-POL-004, REQ-QA-001, REQ-QA-004, REQ-QA-007 |
| plan.md §17 R3 Ataques de apresentação e injeção | ADR-0007, REQ-LIV-004, REQ-LIV-005, REQ-SEC-001 |
| plan.md §17 R4 Proteção de templates | ADR-0005, REQ-PRV-003, REQ-PRV-005, REQ-SEC-002, REQ-TPL-002, REQ-TPL-003 |
| plan.md §17 R5 Complexidade multiplataforma | ADR-0002, ADR-0009, REQ-PLT-001, REQ-PLT-002, REQ-PLT-004, REQ-PLT-005 |
| plan.md §17 R6 Licenciamento de modelos e dependências | ADR-0001, ADR-0008, REQ-LEG-001, REQ-LEG-003, REQ-SEC-005 |
| plan.md §17 R7 Alegações de segurança sem evidência | ADR-0007, REQ-LEG-005, REQ-OFF-005, REQ-QA-005, REQ-QA-006 |
| plan-revised.md P1 Licença dos modelos pré-benchmark | ADR-0008, REQ-LEG-001, REQ-MOD-004 |
| plan-revised.md P2 Licença do repositório e definição de derivados | ADR-0001, REQ-LEG-002, REQ-LEG-003 |
| plan-revised.md P3 Modelo de confiança do offline e vinculação | ADR-0003, REQ-OFF-001, REQ-OFF-002, REQ-OFF-004, REQ-OFF-005, REQ-SEC-006 |
| plan-revised.md P4 Template versionado por modelo e novo enrollment | ADR-0005, REQ-ENR-006, REQ-TPL-004, REQ-TPL-005 |
| plan-revised.md P5 Metas por estágio e faixa de aparelho | ADR-0006, REQ-PRF-001, REQ-PRF-002, REQ-PRF-003, REQ-PRF-004, REQ-PRF-005 |
| plan-revised.md L1 Padrões de referência ISO/IEC e CEN/TS | ADR-0007, REQ-QA-005, REQ-QA-009, REQ-QA-010, REQ-QA-011 |
| plan-revised.md L2 Fairness demográfico e FTA/FTE | ADR-0007, REQ-QA-003, REQ-QA-004 |
| plan-revised.md L3 Spike mínimo de iOS no PoC | ADR-0009, REQ-PLT-004 |
| plan-revised.md L4 FFI, runtimes candidatos e fim do NNAPI | ADR-0009, REQ-MOD-003, REQ-PLT-005 |
| plan-revised.md L5 Proteção de pesos dos modelos | ADR-0008, REQ-MOD-006 |
| plan-revised.md L6 Telemetria zero por padrão e opt-in | ADR-0004, REQ-PRV-001, REQ-PRV-002 |
| plan-revised.md L7 Medição separada do pipeline de frames YUV->RGB | ADR-0006, REQ-PRF-003 |
| plan-revised.md A1 Threat model e desenho criptográfico no PoC/MVP | ADR-0003, ADR-0005, REQ-SEC-003, REQ-TPL-003 |
| plan-revised.md A2 Licenças de modelos no PoC e repo privado até revisão | ADR-0001, ADR-0008, REQ-LEG-001, REQ-LEG-002 |
| plan-revised.md A3 Spike iOS e escolha de FFI no PoC | ADR-0009, REQ-PLT-004, REQ-PLT-005 |
| plan-revised.md A4 Decisões pendentes de template, re-enrollment, assurance e pesos | ADR-0003, ADR-0005, ADR-0008, REQ-ENR-006, REQ-MOD-006, REQ-OFF-001, REQ-TPL-004 |
