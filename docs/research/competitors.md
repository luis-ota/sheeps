# Pesquisa de concorrentes e posicionamento

**Data de corte:** 24/11/2026  
**Metodo:** pesquisa documental em paginas oficiais, documentacao e repositorios publicos. Os fatos abaixo sao afirmacoes publicadas pelos proprios produtos; nao houve teste pratico, benchmark ou validacao independente. Inferencias estao identificadas.

## 1. Conclusao executiva

- O mercado ja se dividiu em tres modelos: **workspace-chat na nuvem** (`agentes.chat`, Grok Bot), **app local de agentes** (OpenBot, MausBot) e **runtime de terminais** (Herdr).
- Quatro dos cinco produtos analisados adotam **"use a IA que voce ja paga"**. A monetizacao visivel migrou de tokens para **execucao sempre ativa, colaboracao, governanca e distribuicao**.
- `agentes.chat` lidera documentalmente em **governanca para times nao tecnicos**; Grok Bot em **experiencia autonoma e integrada ao trabalho existente**; MausBot em **onboarding simples e app open source**; OpenBot em **flexibilidade de executores locais**; Herdr em **controle terminal-native, persistencia e extensibilidade**.
- **Inferencia principal:** a oportunidade nao e construir "outro multiplexer" nem "outro chat de bots". E criar um **plano de controle terminal-native, local-first e policy-first**: varios agentes, permissoes explicitas, custo rastreavel, execucao reproduzivel e prova do trabalho realizado.

## 2. Matriz comparativa

| Produto | Proposta de valor e publico | Distribuicao / execucao | Autonomia e integracoes | Onboarding | Monetizacao visivel | Lacuna exploravel — inferencia |
|---|---|---|---|---|---|---|
| **agentes.chat** [1] | Workspace parecido com Slack/Teams, com pessoas e agentes nos mesmos canais; times multidisciplinares, sem necessidade de programar. | Nuvem sempre ativa; navegador, desktop e celular como clientes; self-host gratuito. | Rotinas por horario/evento; missoes multi-dia em beta; 58 atalhos MCP para 56 fornecedores; agente tem funcao, responsavel, orcamento e niveis de acesso. | Cria workspace, escolhe plano/modelo e cria agente por funcao; um agente-anfitriao guia os primeiros passos. | **US$29 / US$49 / US$99 por mes**, conforme workspace; anual reduz para US$24/40/82. IA sempre a parte. Produto em beta aberto. | Forte em governanca, mas preso a superficie chat/nuvem; computador do agente ainda beta. Terminal pode oferecer o mesmo controle sem substituir o fluxo do desenvolvedor. |
| **OpenBot** [2] | Workspace desktop local-first de "colegas persistentes"; usuarios tecnicos, equipes e agencias. | macOS, Windows, Linux; apps moveis; VPS/Docker self-host; servidor gerenciado opcional. | Multiplos CLIs/ACP, filas locais, canais, transferencia de arquivos, navegador e Computer Use; workflows com etapas de aprovacao. | Instala app; onboarding pode baixar o CLI do provedor; criacao de agente por prompt. | Gratis para uso pessoal/nao comercial. Licencas anuais exibidas: **EUR 7,20** para 1 membro e **EUR 18** para 2 + EUR 10,80 por adicional. Servidores: **EUR 24/40/80 por mes, cobrados anualmente**. Licencas gratuitas ate 01/12/2026. IA a parte. | README alerta acesso total sem confirmacao por acao apos consentimento inicial. Licenca e source-available/nao comercial, nao open source OSI. Espaco para alternativa realmente aberta e segura por padrao. |
| **MausBot** [3] | Chat aberto para um "time de bots" pessoal ou corporativo; trabalho cotidiano, nao apenas codigo. | Desktop local; servidor em `127.0.0.1`; celular como companheiro; Cloud opcional sempre ativo. | Muitos CLIs; Composio para apps; automacoes por frase, horario, webhook e eventos; voz; bots delegam trabalho entre si. Aprovacao de comandos/arquivos e configuravel. | Fluxo explicito em quatro passos: instalar, conectar um provedor, criar bot, enviar tarefa pequena. | App **gratis Apache 2.0**; Cloud **US$15/49/99**; Team **US$40 para 2 + US$20/pessoa**; Business self-hosted **US$299/mes**. IA a parte. Pasta `enterprise/` tem licenca propria. | Bots novos comecam com acesso total; integracoes e nuvem criam dependencias externas. Terminal pode entregar colaboracao e memoria sem replicar um app de mensagens. |
| **Grok Bot** [4] | "Colega de IA" gerenciado que executa trabalho de ponta a ponta; profissionais, equipes e knowledge work. | Computador persistente na nuvem por conta; desktop, iOS, Android, Slack, Teams, Meet e Zoom; sem self-host. | Iniciativa proativa, rotinas, memoria, demonstracao de workflows, delegacao entre bots e participacao em reunioes. Modelo e escolhido pelo fornecedor. | Download, login, criacao por instrucoes ou voz; guia oficial relata configuracao em **10–15 minutos**. | Incluido em **US$30 / US$100 / US$200**; pool semanal compartilhado com outros produtos e excedente cobrado. Teams a partir de **US$30/assento/mes**; Enterprise sob contrato. | Sem escolha de modelo ou self-host; bots compartilham arquivos, sessoes e logins do mesmo computador — nao sao fronteira de seguranca. Pool nao e publicado em unidades absolutas. |
| **Herdr / herdr-core** [5] | Runtime minimalista para agentes de codigo: terminais persistentes, multiplas maquinas e agentes que coordenam outros agentes. | Core local ou acessado por SSH; TUI e app sao clientes; mobile conecta-se as maquinas; sem conta. | Qualquer programa de terminal; status por **OSC 7501**; `run`, `send`, `wait`, `read`, `attach`; API OpenRPC; layouts/mods versionaveis. App e TUI sao programas separados. | Instalacao de uma linha; `hc --skill`; o agente le `AGENTS.md` e pode modificar layouts/mods. | **Gratis, Apache 2.0**; nenhum plano pago publicado nas paginas consultadas. Runtime se compromete a permanecer livre. | Core declara explicitamente que **nao e sandbox nem permission broker**. A camada de seguranca, auditoria e orquestracao de negocio pode ficar acima dele. |

## 3. Leitura por dimensao

### Proposta de valor e publico

- **`agentes.chat` e Grok Bot** vendem um colega de trabalho, nao uma ferramenta para programadores. A diferenca e que `agentes.chat` enfatiza memoria organizacional, responsavel humano e orcamento por agente; Grok Bot enfatiza iniciativa, computador proprio e execucao 24/7. [1][4]
- **OpenBot e MausBot** tentam democratizar o time de agentes sem criar outro modelo de IA. OpenBot e mais tecnico e multiprovider; MausBot prioriza uma interface de chat acessivel, voz e automacoes cotidianas. [2][3]
- **Herdr** evita criar outro agente: ele possui os terminais e fornece primitivas para que os agentes existentes trabalhem melhor. [5]

### Onboarding e autonomia

- O onboarding mais explicito e o de **MausBot**, por comecar com uma tarefa pequena e util. Grok Bot tambem comunica um curto tempo de setup. [3][4]
- **Herdr** tem bom onboarding para usuarios e agentes que ja vivem no terminal, mas exige familiaridade com CLIs, SSH e permissoes locais.
- Ha uma tensao central entre autonomia e seguranca:
  - `agentes.chat`: aprovacao para merge, deploy, rollback e acoes sensiveis;
  - Grok Bot: regras "Ask first" e Auto Review, mas execucao em ambiente compartilhado;
  - OpenBot e MausBot: acesso total disponivel/configuravel;
  - Herdr Core: sem mediacao de permissoes; estado "blocked" nao e uma barreira de acesso. [1]–[5]

### Integracoes

- `agentes.chat`: MCP e conectores de negocio, com escopo por agente. [1]
- OpenBot: adaptadores para CLIs/ACP, navegador e controle de computador. [2]
- MausBot: Composio para centenas de apps, alem de webhooks e eventos. [3]
- Grok Bot: conectores, Vault, sites e MCP/skills; o fornecedor escolhe o modelo. [4]
- Herdr: integra por terminal, SSH e protocolo aberto; nao concentra conectores de SaaS. [5]

### Precificacao

**Fato:** os modelos visiveis sao:

1. **Workspace/self-hosted:** `agentes.chat`.
2. **Licenca comercial + servidor:** OpenBot.
3. **App gratuito + nuvem opcional:** MausBot.
4. **Assinatura com uso incluido:** Grok Bot.
5. **Runtime gratuito:** Herdr.

**Inferencia:** competir por preco de infraestrutura ou revender uso de IA e fragil. O produto alternativo deve cobrar por **controle, confianca, colaboracao e operacao previsivel**, mantendo a IA e os executores do cliente.

## 4. Lacunas que um produto no terminal pode explorar

### A. Governanca executavel, nao apenas instrucional

Herdr Core nao e permission broker; OpenBot e MausBot permitem acesso total; `agentes.chat` resolve governanca, mas dentro de um workspace-chat na nuvem. [1]–[3][5]

**Oportunidade:** aprovacoes no terminal vinculadas ao **comando, diff, arquivo ou transacao exatos**, com:

- allow/deny por repositorio, branch, ferramenta e ambiente;
- sandbox para acoes arriscadas;
- trilha de auditoria local e exportavel;
- regras versionadas no repositorio.

### B. Missoes reproduziveis, nao so conversas persistentes

Todos tem algum tipo de rotina ou workflow. Nao encontrei, nas paginas revisadas, uma proposta terminal-native centrada em **DAG de missoes com dependencias, retries, idempotencia, checkpoints e replay**. Isso e uma lacuna documental, nao prova de ausencia.

**Oportunidade:** transformar uma tarefa em uma execucao auditavel: entrada -> passos -> artefatos -> decisoes humanas -> resultado final.

### C. Memoria e politica "as code"

`agentes.chat` oferece wiki e memoria da empresa; Herdr mantem layouts e configuracoes em arquivos simples. [1][5]

**Oportunidade:** memoria de equipe escopada por repositorio, decisoes revisaveis por PR e portabilidade entre maquinas, modelos e agentes — sem banco proprietario obrigatorio.

### D. Observabilidade e custo por execucao

`agentes.chat` controla orcamento de API por agente; Grok Bot usa pool compartilhado e nao mostra o modelo subjacente por requisicao. [1][4]

**Oportunidade:** ledger terminal-native com custo, tokens, ferramentas, duracao e resultado por projeto/missao; alertas antes do estouro; exportacao JSON para CI e analise.

### E. Colaboracao sem outro app de chat

OpenBot, MausBot e `agentes.chat` ja colaboram, mas por canais e interfaces graficas. [1]–[3]

**Oportunidade:** fila compartilhada de tarefas, ownership, handoff assincrono e notificacoes no terminal, integrada a Git, issues e PRs — sem exigir que a equipe migre para outro chat.

### F. Onboarding seguro por padrao

**Oportunidade:** um comando que detecta repositorio, CLIs e `hc`, propoe um perfil minimo de permissoes, executa um dry-run e so entao libera a primeira missao. O diferencial seria comecar com autonomia util **sem comecar com acesso total**.

## 5. Posicionamento recomendado

### Posicao

> **Plano de controle no terminal para times de engenharia: execute varios agentes, limite o que eles podem fazer e tenha prova do que foi feito — sem trocar de modelo nem adotar outro chat.**

### Publico inicial

Desenvolvedores e pequenas equipes que ja executam **dois ou mais agentes de codigo**, em varios repositorios ou maquinas, especialmente os que sentem falta de:

- controle de permissoes;
- rastreabilidade de decisoes;
- retomada confiavel;
- visao de custo;
- automacao reproduzivel.

### Escopo de MVP recomendado

1. **Runtime adaptavel:** usar ou interoperar com `hc`, CLIs e ACP, sem dono de modelo.
2. **Policy engine:** permissoes e aprovacoes explicitas por acao.
3. **Missoes:** etapas, dependencias, retries e artefatos.
4. **Auditoria e custo:** log estruturado por execucao.
5. **Memoria de repositorio:** arquivos versionaveis e portateis.

### Monetizacao sugerida — inferencia

- **Gratis:** uso individual, local, um usuario.
- **Pago:** memoria e politicas compartilhadas, RBAC/SSO, auditoria central, execucao gerenciada e suporte.
- **Nao cobrar/reembalar IA:** manter planos e chaves do cliente.

### O que evitar

- Clone de multiplexer competindo apenas com Herdr.
- Clone de chat competindo com quatro produtos ja estabelecidos.
- Marketplace generico de bots.
- Automacao visual fragil como diferencial principal.
- Prometer "totalmente seguro" enquanto executa shell com privilegios amplos.

## 6. Riscos

1. **Comoditizacao rapida:** Herdr ja oferece runtime aberto e forte; OpenBot e MausBot ja cobrem colaboracao local; Grok Bot pode empacotar capacidade equivalente numa assinatura. [2]–[5]
2. **Seguranca:** shell e uma superficie de alto impacto. Herdr Core documenta que nao isola agentes; MausBot e OpenBot admitem acesso total. Um incidente pode destruir confianca. [2][3][5]
3. **Licenciamento:** OpenBot e source-available sob PolyForm Noncommercial; sua licenca comercial veda uso para construir produto concorrente e exige consentimento para embedding. Nao derivar sem revisao juridica. [2]
4. **Dependencia de provedores:** regras de uso de assinaturas, conectores e modelos podem mudar. `agentes.chat`, por exemplo, documenta restricoes de planos de provedores. [1][2]
5. **Confianca no status:** no Core, status vem do programa via OSC 7501; programas sem suporte nao fornecem estado. Automacao nao pode tratar "idle" como autorizacao para aprovar. [5]
6. **Recuperacao:** persistencia ao fechar o cliente e diferente de retomar trabalho apos reinicio da maquina. A documentacao do Herdr distingue restauracao de layout, sessao nativa e handoff experimental. [5]
7. **Privacidade:** local-first reduz transporte, mas prompts, conectores e provedores ainda recebem dados; o estado do Herdr Core nao e cifrado pelo core. [5]
8. **Adocao:** terminal e excelente para o publico inicial, mas limitado para compradores nao tecnicos. Expansao enterprise exigira interface complementar, nao apenas TUI.
9. **Evidencia:** este relatorio se baseia em documentacao publica. Recursos beta, "coming soon", precos e limites podem mudar; desempenho real e ROI precisam de piloto.

## 7. Fontes

Todas consultadas em **24/11/2026**, salvo quando indicado.

### [1] agentes.chat

- https://agentes.chat/pt — produto e planos.
- https://agentes.chat/pt/sobre — atualizado em 14/11/2026.
- https://agentes.chat/pt/docs/workspace-computer — atualizado em 14/11/2026.
- https://agentes.chat/pt/atualizacoes — publicacoes de 24/11/2026.

### [2] OpenBot

- https://openbot.run/pt — produto, recursos e distribuicao.
- https://openbot.run/pt/pricing — precos anuais exibidos em EUR.
- https://openbot.run/commercial-license — atualizado em 29/10/2026.
- https://github.com/nightly-labs/openbot — README, executores, arquitetura e aviso de permissoes.
- https://openbot.run/guides/ai-agent-workflow — guia de 12/11/2026.

### [3] MausBot

- https://mausbot.com/ — produto, onboarding e arquitetura local.
- https://mausbot.com/pricing — planos individuais, Team e Business.
- https://mausbot.com/guides/open-source-ai-agent-team — conferido em 08/11/2026.
- https://mausbot.com/blog/meet-mausbot — atualizado em 15/11/2026.

### [4] Grok Bot

- https://x.ai/bot — proposta, recursos e precos.
- https://x.ai/pricing — planos e pool de uso.
- https://x.ai/bot/guides/grok-bot-101 — guia de 11/09/2026.
- https://docs.x.ai/grok-bot/faq — modelo, permissoes, dados, plataformas e cobranca.
- https://docs.x.ai/x-subscription/grok-bot — inclusao e pool compartilhado.

### [5] Herdr

- https://herdr.dev/ — app, execucao e agentes.
- https://herdr.dev/core/ — runtime e comandos.
- https://herdr.dev/download/ — instalacao e gratuidade.
- https://herdr.dev/guide/ — onboarding via agente.
- https://github.com/herdrdev/herdr-core/blob/master/docs/security.md — limites de sandbox, acesso e estado.
- https://herdr.dev/blog/herdr-is-joining-y-combinator/ — 06/08/2026; compromisso com runtime aberto.
- https://herdr.dev/tui/docs/session-state/ — documentacao da versao 0.9.5; persistencia e restauracao.
