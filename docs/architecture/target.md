# Arquitetura alvo do Sheeps

**Status:** proposta de pesquisa, nao aprovada.  
**Data:** 24/11/2026  
**Premissa:** Sheeps e um control plane local-first sobre `herdr-core`; Herdr executa terminais, Sheeps decide e registra.

Consulte primeiro o [estudo do herdr-core](../research/herdr-core.md) para capacidades e limites verificados.

## 1. Visao geral

```text
┌──────────────────────────────────────────────────────────────┐
│ Experiencia                                                  │
│ TUI Sheeps · CLI · Web/desktop opcional · Chat · MCP         │
└─────────────────────────────┬────────────────────────────────┘
                              │
┌─────────────────────────────▼────────────────────────────────┐
│ API e identidade                                             │
│ Autenticacao · RBAC · membership · rate limits · auditoria   │
└─────────────────────────────┬────────────────────────────────┘
                              │
┌─────────────────────────────▼────────────────────────────────┐
│ Control plane do Sheeps                                      │
│ Bot Registry · Run Coordinator · Mailbox · Policy Engine     │
│ Approval Service · Memory · Scheduler · Connector Broker     │
└───────────┬───────────────────────────────┬──────────────────┘
            │                               │
┌───────────▼──────────────┐    ┌───────────▼──────────────────┐
│ Fila e estado duravel    │    │ Observabilidade              │
│ SQLite/Postgres          │    │ Logs · traces · metricas     │
│ Outbox/inbox · runs      │    │ Timeline · custo · auditoria │
└───────────┬──────────────┘    └───────────────────────────────┘
            │
┌───────────▼──────────────────────────────────────────────────┐
│ Runtime Adapter                                              │
│ Herdr Client · Provider Adapters · reconciliacao de eventos  │
└───────────┬──────────────────────────────────────────────────┘
            │ socket local / hc connect / SSH
┌───────────▼──────────────────────────────────────────────────┐
│ Execution hosts                                              │
│ Sandbox/VM ou usuario dedicado                               │
│  └─ herdr-core → holder → PTY → agente + processos filhos     │
└──────────────────────────────────────────────────────────────┘
```

## 2. Camadas e componentes

### 2.1 Experiencia

- **TUI Sheeps:** interface primaria, terminal-native.
- **CLI:** automacao e depuracao.
- **Inbox:** estados “trabalhando”, “precisa de voce”, “pronto para revisao”, “falhou”.
- **Attach:** observar ou assumir o terminal real.
- **Web/mobile/chat:** adaptadores posteriores sobre a mesma API.

### 2.2 Control plane

- **Bot Registry:** identidade, papel, instrucoes, provedor, workspace, ferramentas, orcamento, proprietario e versao da politica.
- **Run Coordinator:** maquina de estados e ciclo de vida de cada execucao.
- **Mailbox:** mensagens entre pessoas, bots e runs.
- **Policy Engine:** decide o que pode executar sem aprovacao.
- **Approval Service:** pedidos com payload exato, expiracao e identidade do aprovador.
- **Scheduler:** cron, eventos e execucoes manuais.
- **Memory Service:** recuperacao e consolidacao de conhecimento.
- **Connector Broker:** executa acoes externas sem entregar segredos ao modelo.

### 2.3 Runtime Adapter

- Encapsula JSON-RPC do `hc`.
- Mantem uma conexao de eventos por Core.
- Reconcilia snapshots apos reconexao.
- Traduz status do Core para estados do Sheeps.
- Gerencia labels como `sheeps=true`, `bot_id`, `run_id`, `attempt`.
- Implementa cancelamento em arvore de terminais filhos.
- Esconde detalhes volateis do Herdr do dominio.

### 2.4 Provider Adapters

Cada adapter deve declarar:

- Comando e argumentos de inicio.
- Modo de permissao suportado.
- Forma de detectar inicio e conclusao.
- Como capturar session ID, quando disponivel.
- Como extrair uso/custo, quando disponivel.
- Como retomar apos falha ou reboot.
- Quais acoes exigem aprovacao humana.

O terminal e o adaptador universal; SDKs, ACP ou protocolos nativos sao complementares quando fornecem dados estruturados.

### 2.5 Data plane

- **MVP:** SQLite em WAL, um writer, transacoes sincronas.
- **Escala/equipe:** PostgreSQL e fila duravel, por exemplo `pg-boss`.
- Artefatos em filesystem versionado ou object storage.
- Transcricoes podem ser persistidas, mas nao devem ser enviadas por padrao a telemetria.

Bun documenta WAL como adequado para leitores concorrentes e um escritor; transacoes assincronas nao devem envolver `await` dentro do callback transacional. [18]  
O `pg-boss` oferece schedules, retries, backoff, heartbeat, singleton e chaves de deduplicacao. [19]

## 3. Modelo de dominio

| Entidade | Responsabilidade |
|---|---|
| **Bot** | Identidade persistente, instrucoes, provedor e politicas |
| **Thread** | Conversa/contexto duravel associado a um bot |
| **Run** | Uma tarefa com inicio, fim e criterios de aceite |
| **Attempt** | Uma tentativa de execucao do run |
| **Terminal binding** | Vinculo entre attempt e terminal do `hc` |
| **Approval** | Acao sensivel aguardando decisao humana |
| **Artifact** | Arquivo, relatorio, diff ou saida produzida |
| **Memory** | Fato, decisao, preferencia, licao ou procedimento |
| **Schedule** | Gatilho recorrente ou eventual |
| **Connector grant** | Autorizacao escopada para um servico externo |

### Maquina de estados do run

```text
queued
  → provisioning
  → starting
  → running
      → waiting_approval → running
      → blocked_human    → running
      → needs_review
      → succeeded
      → failed
      → cancelled
      → unknown
```

Regras:

- `idle` do Core nao significa sucesso.
- `done` significa “resultado pronto para inspecao”, nao “aceito”.
- `blocked` deve ser classificado como permissao, pergunta ou autenticacao.
- Ausencia de status ou falha de classificacao vira `unknown`.
- Exit deve ser combinado com criterios de aceite e artefatos.
- Toda transicao grave registra `policy_version`, `attempt` e IDs de correlacao.

## 4. Fluxo de execucao

1. **Ingresso**  
   TUI, CLI, chat ou webhook envia a tarefa. A API autentica e normaliza o pedido.

2. **Criacao do run**  
   O Sheeps cria o run com uma chave de idempotencia e congela um snapshot da configuracao do bot e da politica.

3. **Pre-flight**  
   Verifica orcamento, conectores permitidos, risco da tarefa, disponibilidade do executor e criterios de aceite.

4. **Agendamento**  
   A fila escolhe um executor, adquire o lock do workspace e reserva recursos.

5. **Provisionamento**  
   Cria branch/worktree, diretorio de artefatos e ambiente. Injeta apenas segredos necessarios naquele run.

6. **Inicio no Herdr**  
   Cria um terminal com labels de rastreabilidade, inicia o provider adapter e envia a tarefa. O wrapper reporta `working` via OSC 7501 quando o provedor ainda nao o fizer.

7. **Acompanhamento**  
   Consome eventos do Core, atualiza o run, detecta timeouts, silencio anormal e perda de conexao. Em `missed`, reconstroi o estado por leituras autoritativas.

8. **Aprovacao ou bloqueio**  
   O run pausa. A interface mostra acao exata, motivo, destino, payload e expiracao. Nenhum agente pode aprovar a si proprio.

9. **Conclusao**  
   Le resultado e artefatos, executa verificacoes, classifica sucesso/falha e extrai memoria candidata.

10. **Limpeza**  
    Libera lock, encerra processos filhos, remove segredos temporarios e preserva auditoria. Retries so sao automaticos para falhas transientes de infraestrutura.

### Delegacao entre agentes

Usar parent-child do Herdr para ciclo de vida, mas **mensagens estruturadas do Sheeps** para resultados.

O modelo nao deve receber `hc` irrestrito por padrao. Ele deve receber uma ferramenta como `delegate_task`, que aplica:

- escopo do destinatario;
- orcamento;
- workspace permitido;
- limite de profundidade;
- prazo;
- politica de aprovacao herdada ou mais restrita.

Um caso particular e o [capataz](capataz.md): uma ovelha com grants de gestao, que propoe planos e nunca aprova. Ele nao cria um segundo modelo de dominio; reusa bot, run, cerca, aprovacao e rastro, acrescentando intent, plano congelado e auditoria encadeada como evolucao pos-MVP. A liberacao e por fases F0–F3, com mutacoes amplas apenas apos o gate de seguranca/testes.

## 5. Isolamento e seguranca

### 5.1 Perfis de execucao

| Perfil | Isolamento | Uso |
|---|---|---|
| **Trusted local** | Usuario dedicado, workspace restrito | Tarefas internas explicitamente confiaveis |
| **Sandbox** | Container/VM descartavel por bot ou run | Padrao para codigo ou conteudo nao confiavel |
| **Remote** | Host separado, SSH/Tailscale, Core remoto | Execucao sempre ligada ou dados que devem permanecer em outra maquina |

Recomendacao: **Sandbox como padrao**, trusted local como opt-in consciente.

### 5.2 Controles obrigatorios

- Nunca executar Core ou agentes como root.
- Um Core por dominio de confianca; nao compartilhar sessao entre bots nao confiaveis.
- Workspace montado read-write; restante do filesystem read-only.
- Sem Docker socket, chaves SSH do host, credenciais cloud ou token administrativo do Sheeps dentro do sandbox.
- Egress por allowlist; bloquear metadata endpoints e redes internas.
- Segredos injetados por run, com curta duracao.
- Broker de conectores fora do sandbox.
- Prompts, paginas web e saidas de ferramentas tratados como dados nao confiaveis.
- Aprovacoes vinculadas ao hash do payload, versao da politica e expiracao.
- Webhooks assinados, com replay protection.
- Logs e telemetria com redacao; conteudo de terminal nao sai da maquina por padrao.
- Supply chain: fixar versao do `hc`, verificar hashes e acompanhar o changelog. O Core nao oferece assinatura independente do manifesto em todos os cenarios. [3]

### 5.3 O problema da aprovacao por terminal

O Core nao e permission broker. `blocked` pode bloquear um `send` normal, mas `force` contorna isso. [3][5]

Portanto:

- nao usar parsing de tela como autoridade para aprovar comandos;
- nao usar `send --force` automaticamente;
- permissoes do provider e sandbox sao a primeira barreira;
- aprovacoes do Sheeps devem ocorrer em acoes externas estruturadas: enviar mensagem, publicar, merge, deploy, pagar, apagar;
- prompts de permissao do provider devem ir para humanos no MVP.

## 6. Memoria

Adotar cinco camadas:

1. **Working context:** estado atual do run.
2. **Episodic:** resumos de runs, decisoes e artefatos.
3. **Semantic:** fatos, preferencias e relacoes.
4. **Procedural:** skills e playbooks versionados.
5. **Team knowledge:** conhecimento compartilhado e revisavel.

Regras:

- toda memoria tem escopo, origem, data, confianca e status de verificacao;
- conteudo externo entra como “nao confiavel”;
- memoria nunca concede permissao;
- segredos e credenciais sao rejeitados;
- consolidacao ocorre apos o run, nao durante cada passo;
- usuario pode editar, arquivar e esquecer;
- MVP: SQLite FTS e arquivos Markdown por bot; busca vetorial e opcional posterior.

Esse modelo segue os padroes publicos de memoria, aprovacoes e rotinas do agentes.chat. [13][14]

## 7. Filas e scheduler

### Semantica recomendada

- fila duravel com estados `created`, `active`, `retry`, `completed`, `failed`, `cancelled`;
- um run ativo por bot no MVP;
- lock exclusivo por workspace para escrita;
- prioridade para interacao humana sobre rotinas;
- backoff exponencial com jitter;
- retry apenas para erro transiente;
- nunca reexecutar automaticamente acao externa sem idempotency key;
- outbox transacional para mensagens e acoes externas;
- inbox para eventos recebidos;
- cron com timezone explicito e politica de ocorrencias perdidas;
- rotina nunca sobreposta a ela mesma;
- pausa apos falhas repetidas;
- orcamento verificado antes de cada chamada ao provedor.

No alvo com PostgreSQL, `pg-boss` cobre schedule, singleton, retry, heartbeat e dead-letter. [19]

## 8. Observabilidade

### Eventos e timeline

Cada run deve ter uma timeline com:

- criacao e gatilho;
- provisionamento;
- inicio do terminal;
- mudancas de status;
- aprovacoes e decisoes;
- delegados;
- artefatos;
- conclusao e motivo;
- custos e retries.

### Metricas

- profundidade e idade da fila;
- runs ativos por bot/host;
- tempo ate primeiro output;
- tempo bloqueado aguardando humano;
- latencia de aprovacao;
- taxa de sucesso, falha e retry;
- custo por bot/run;
- CPU, RAM e disco por executor;
- atraso do consumidor de eventos;
- frequencia de reconciliacao e `events_lost`.

### Logs, traces e auditoria

- OpenTelemetry para traces e metricas.
- Logs estruturados com `run_id`, `attempt_id`, `bot_id`, `terminal`.
- Auditoria append-only para decisoes de politica e aprovacao.
- Telemetria sem prompts, arquivos, nomes de clientes ou conteudo de terminal.
- `sheeps attach --observe` para depuracao sem assumir o input.

## 9. Integracoes

### Nativas

- Herdr Core para terminais, eventos e arquivos.
- Providers via CLI, SDK ou ACP quando disponivel.
- Git para branches, worktrees e artefatos.

### Camada de conectores

- MCP para ferramentas externas.
- GitHub/GitLab, Sentry, Linear, Notion, Drive, Slack.
- Acoes de leitura liberadas por escopo.
- Escritas sensiveis passam pelo Approval Service.

### Canais de interacao

- TUI e CLI primeiro.
- Slack/Telegram/Discord/WhatsApp depois.
- Web e mobile sobre a mesma API.
- Voz e computer use sao extensoes, nao requisitos do Core.

Os padroes de produto vindos de OpenBot, MausBot e Grok Bot sao uteis: bots persistentes, threads independentes, handoff, rotinas, inbox e attach ao vivo. [15–17]

## 10. Estrategia de testes

### Unitarios

- maquina de estados do run;
- Policy Engine e matriz de aprovacao;
- idempotencia e transicoes da fila;
- redacao de segredos;
- escopo e resolucao de memoria;
- validacao de webhooks.

### Contrato

- testar contra o OpenRPC da versao fixada do `hc`;
- validar respostas, erros e campos opcionais;
- garantir compatibilidade com versoes minimas suportadas;
- nunca confiar em IDs ou nomes previstos; usar os retornados pelo Core.

### Integracao com Core real

Usar `HC_SESSION` e diretorios XDG descartaveis. [3]

- agente falso deterministico que emite OSC 7501;
- fluxos `idle → working → blocked → done/error`;
- prompt grande e bracketed paste;
- exit com e sem codigo;
- filhos, delegacao e cancelamento em arvore;
- `server restart`, update e perda do holder;
- `keep`, perda de programa e recuperacao com shell novo;
- reconexao de maquina remota;
- eventos atrasados, `missed` e sequencia reiniciada;
- disco cheio, `spawn_pending` e nome duplicado.

### E2E

- criar bot;
- enviar tarefa;
- trabalhar em worktree;
- solicitar aprovacao;
- aprovar/recusar;
- entregar artefato;
- revisar e concluir;
- assumir terminal e interromper.

### Seguranca e caos

- prompt injection tentando acessar outro workspace;
- tentativa de exfiltracao por conector;
- aprovacao replayada ou expirada;
- webhook forjado;
- SSRF e acesso a metadata cloud;
- kill do Core, holder, container e rede;
- verificar ausencia de efeitos externos duplicados.

CI deve rodar em `instabox-medium`, com `hc` fixado e estado isolado, conforme o padrao de infraestrutura adotado pelo projeto.

## 11. MVP recomendado

### Objetivo

Entregar **bots autonomos locais, terminal-first, com isolamento, aprovacao e persistencia**, sem tentar reproduzir todas as plataformas de uma vez.

### Incluido

- Linux inicialmente; macOS depois.
- TUI e CLI do Sheeps.
- Um provider inicial, preferencialmente OpenCode ou Codex, mais adapter terminal generico.
- Bots persistentes e runs/threads independentes.
- Um terminal Herdr por run.
- SQLite WAL com fila e outbox duraveis.
- Agendamento manual e cron simples.
- Limite de um run ativo por bot.
- Worktree/branch por run.
- Sandbox descartavel como padrao.
- Aprovacao para merge, deploy, envio externo e delecao.
- Memoria FTS basica e resumos de runs.
- Inbox, timeline, logs e attach.
- Uma integracao segura, por exemplo GitHub read-only + abertura de PR mediante aprovacao.
- Delegacao limitada via ferramenta do Sheeps.

### Fora do MVP

- multi-tenancy;
- marketplace de bots;
- voz;
- computer use;
- autoaperfeicoamento irrestrito;
- juiz LLM para cada comando;
- retomada garantida da conversa interna do provider apos reboot;
- multiplos provedores com paridade total;
- workflows visuais complexos;
- cloud gerenciado.

### Evolucao sugerida

1. **Spike:** provar Core, status, isolamento e recuperacao.
2. **MVP local:** um bot, um run, uma fila, uma aprovacao.
3. **Produto:** multiplos bots, rotinas, memoria e conectores.
4. **Equipe:** Postgres, RBAC, multi-host e canais compartilhados.
5. **Plataforma:** templates, workflows, telemetria avancada e cloud opcional.

## 12. Incertezas e experimentos necessarios

| Hipotese | Experimento | Criterio de aceite |
|---|---|---|
| E possivel retomar a conversa do provider apos cold restart | Rodar tarefa, capturar session ID, encerrar Core e reiniciar host | Mesmo contexto recuperado ou fallback explicito sem rerun |
| Status OSC 7501 e confiavel nos providers escolhidos | Testar sucesso, bloqueio, cancelamento e erro em cada CLI | Nenhum `idle` falso tratado como autorizacao para enviar input |
| `terminal.wait` distingue turno corretamente | Enviar varios prompts e observar `turn`, `started` e status | Cada prompt corresponde ao turno esperado |
| Aprovacoes podem ser exatas o bastante | Comparar telas do provider com SDK/ACP disponivel | Acao identificavel sem scraping; caso contrario, aprovacao sempre humana |
| Sandbox realmente contem o agente | Tentar escapar por filesystem, rede, processos filhos e socket do Core | Acesso somente ao workspace e egress permitido |
| Cancelamento encerra toda a arvore | Criar filhos e processos destacados e cancelar o run | Nenhum processo sobrevive a destruicao do sandbox |
| Reconciliacao cobre perda de eventos | Derrubar subscriber, atrasar leitura e reconectar | Estado final igual ao snapshot autoritativo |
| Workspaces simultaneos sao seguros | Dois runs editando o mesmo repo | Lock impede conflito ou worktrees isolam completamente |
| Uso/custo pode ser contabilizado | Comparar logs do provider com telemetria disponivel | Custo observavel ou estimativa claramente marcada |
| Core funciona bem em container | Subir `hc` e conectar via `hc connect`/stdio | Attach, eventos, upload e cancelamento funcionam |
| Recursos sao previsiveis | Benchmark com 1, 4 e 8 bots | CPU/RAM dentro do orcamento definido |
| Atualizacoes nao quebram o adapter | Testar versoes minima, atual e preview | Contrato passa ou degrada com erro explicito |

## 13. Recomendacao final

Construir o Sheeps como um **orquestrador local-first sobre `herdr-core`**, com estes limites:

1. **Herdr executa; Sheeps decide.**
2. **Terminal e transporte universal, nao fonte de verdade sobre sucesso.**
3. **Sandbox e padrao; sessao do Herdr nao e isolamento.**
4. **Aprovacao humana protege acoes externas sensiveis.**
5. **Banco duravel do Sheeps e a fonte da verdade; eventos do Core sao sinais.**
6. **Memoria informa, mas nunca amplia permissoes.**
7. **MVP pequeno e verificavel antes de equipes, cloud ou marketplace.**

## 14. Fontes

Acessadas em **24/11/2026**, salvo quando indicado:

1. [Herdr Core — visao geral](https://herdr.dev/core/)
2. [README do herdr-core](https://github.com/herdrdev/herdr-core)
3. [Seguranca e trust do herdr-core](https://github.com/herdrdev/herdr-core/blob/master/docs/security.md)
4. [API do herdr-core](https://github.com/herdrdev/herdr-core/blob/master/schema/README.md)
5. [OpenRPC schema do herdr-core](https://github.com/herdrdev/herdr-core/blob/master/schema/hc.openrpc.json)
6. [Referencia de comandos](https://github.com/herdrdev/herdr-core/blob/master/docs/commands.md)
7. [Templates de agentes](https://github.com/herdrdev/herdr-core/blob/master/docs/templates.md)
8. [Maquinas e SSH](https://github.com/herdrdev/herdr-core/blob/master/docs/machines.md)
9. [Changelog do Core — 0.1.22, 22/11/2026](https://github.com/herdrdev/herdr-core/blob/master/CHANGELOG.md)
10. [Herdr — distincao entre App, Core e TUI](https://herdr.dev/)
11. [Documentacao do Herdr TUI](https://herdr.dev/tui/docs/)
12. [Program Status Protocol — OSC 7501](https://www.superlogical.com/rex/docs/build/program-status)
13. [agentes.chat](https://agentes.chat/)
14. [Memoria](https://agentes.chat/pt/docs/memory), [aprovacoes](https://agentes.chat/pt/docs/approvals) e [rotinas](https://agentes.chat/pt/recursos/rotinas-e-missoes) — paginas atualizadas em 14/11/2026
15. [OpenBot](https://openbot.run/pt) e [README/arquitetura](https://github.com/nightly-labs/openbot)
16. [MausBot](https://mausbot.com/), [seguranca](https://docs.openmausbot.com/docs/security) e [rotinas](https://docs.openmausbot.com/docs/features/automation)
17. [Grok Bot](https://x.ai/bot) e [Grok Bot 101](https://x.ai/bot/guides/grok-bot-101)
18. [Bun SQLite — WAL e transacoes](https://github.com/oven-sh/bun/blob/main/docs/runtime/sqlite.mdx), consultado via Context7
19. [pg-boss — filas, schedules e retries](https://github.com/timgit/pg-boss), consultado via Context7
