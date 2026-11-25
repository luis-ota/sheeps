# Produto, experiencia e MVP do Sheeps

**Status:** proposta de pesquisa, nao aprovada.  
**Data:** 24/11/2026  
**Metodo:** inspecao de paginas publicas, screenshots e documentacao. Os concorrentes nao foram instalados nem testados; afirmacoes sobre eles sao o que os proprios sites documentam.

> **Atualizacao de direcao — 24/11/2026:** o usuario definiu a TUI como superficie principal, com qualidade de OpenCode/Herdr, interacao completa por mouse e teclado e uma ovelhinha para cada bot. Esta fase continua sendo apenas estudo. Veja [direcao de TUI](tui-direction.md).

## 1. Fatos observados

| Superficie | Fatos observados |
|---|---|
| **agentes.chat** | Posiciona-se como chat de equipe com pessoas e agentes, em open beta. Oferece canais, wiki, Drive, tarefas, orcamento e proprietario por agente. O workspace cloud tem computador sempre ligado; cada agente tem usuario, pasta, tela e browser proprios. Modelos vem de assinatura ou API do cliente. Acoes sensiveis pedem aprovacao; merge, deploy e rollback sempre esperam um humano. Rotinas podem ser de leitura ou acao; writes em apps conectados pedem aprovacao. Precos publicos: US$ 29/49/99 por mes. [Home](https://agentes.chat/), [approvals, atualizado em 14/11/2026](https://agentes.chat/docs/approvals), [rotinas, atualizado em 14/11/2026](https://agentes.chat/features/routines-and-missions). |
| **OpenBot** | Workspace desktop local-first, persistente e multi-provider. Agentes tem instrucoes, workspace e conversa proprios; podem trocar mensagens, arquivos e tarefas. Ha workflows com etapas de aprovacao e agendamento, alem de multiplayer. O site diz que dados ficam no computador. O README do projeto, porem, adverte que os agentes rodam com `danger-full-access` e `approvalPolicy: never` apos o consentimento inicial. [Home](https://openbot.run/), [guia de workflows, 17/11/2026](https://openbot.run/guides/ai-agent-workflows), [README](https://github.com/nightly-labs/openbot). |
| **MausBot** | App desktop que transforma CLIs de agentes em chats. Bots tem modelo, instrucoes, pasta, apps, computador e rotinas proprios. Harness local em `127.0.0.1`; dados em `~/.openmausbot`. Templates abrem como rascunho editavel antes da criacao. A documentacao diz que bots comecam em **Full access** e que as aprovacoes dependem do sistema do engine; o MausBot nao adiciona uma camada propria de confirmacao. [Home](https://mausbot.com/), [bots e threads](https://docs.openmausbot.com/docs/features/bots-and-tasks), [approvals](https://docs.openmausbot.com/docs/features/approvals-and-inspector), [security](https://docs.openmausbot.com/docs/security). |
| **Grok Bot** | Foco em “AI teammates” com computador cloud proprio, uso de apps, rotinas, Slack, Microsoft Teams e reunioes. Marketplace por funcoes: vendas, engenharia, marketing, operacoes etc. Acoes sensiveis podem passar por Auto Review. Planos publicos de US$ 30/100/200 por mes. [Produto](https://x.ai/bot), [marketplace](https://x.ai/bot/marketplace), [lancamento 1.0, 11/11/2026](https://x.ai/news/grok-bot-1-0). |
| **Herdr / herdr-core** | Runtime de terminais persistentes. `hc` inicia programas e agentes, permite delegar, esperar, ler, dirigir e anexar; terminais sobrevivem ao fechamento do cliente. Maquinas SSH entram na mesma lista. Templates sao Markdown com comando e instrucoes. API OpenRPC e eventos estao disponiveis. App, TUI e core sao Apache 2.0. **O core nao e sandbox nem permission broker:** programas rodam com o acesso do usuario, nao ha autenticacao separada por cliente e o estado nao e criptografado pelo core. [Core](https://herdr.dev/core/), [README](https://github.com/herdrdev/herdr-core), [security](https://github.com/herdrdev/herdr-core/blob/master/docs/security.md). |
| **Estados do Herdr** | A documentacao do TUI reconhece `working`, `blocked`, `done`, `idle` e `unknown`. `done` e `idle` ainda nao marcado como visto; clientes diferentes podem exibir badges diferentes. `blocked` significa UI de pergunta ou aprovacao reconhecida. A documentacao alerta que `idle` nao autoriza automaticamente uma acao. [Agents](https://herdr.dev/tui/docs/agents/), [automacao](https://herdr.dev/tui/docs/agent-automation/). |

**Conclusao factual:** os quatro concorrentes priorizam chat, desktop ou cloud. O Herdr ja entrega a peca terminal-first — runtime persistente, multi-maquina e delegavel — mas nao entrega, por si so, um produto com papeis, approvals, catalogo e jornadas de trabalho.

## 2. Produto recomendado

> **Sheeps e um plano de controle terminal-first para pastores humanos conduzirem pequenos rebanhos de agentes persistentes em suas proprias maquinas, usando herdr-core como runtime.**

### Promessa central

“Voce entrega um resultado, define a cerca e so e interrompido quando existe uma decisao real.”

### Arquitetura de produto

- **herdr-core / `hc`:** dono dos terminais, processos, eventos, status, maquinas SSH e attach.
- **CLIs de agentes:** Claude Code, Codex, OpenCode, Pi etc.; o Sheeps nao reimplementa o modelo.
- **Sheeps:** identidade da ovelha, pasto, templates, cerca, fila de aprovacoes, recibos de execucao, rotinas e resultados verificaveis.
- **Isolamento real:** container, devcontainer, VM ou usuario Unix separado quando a tarefa nao for confiavel.

### Diferenciacao

| Dimensao | Concorrentes observados | Sheeps recomendado |
|---|---|---|
| Interface principal | Chat ou desktop | **TUI profissional e interativa**; CLI e JSON para automacao |
| Execucao | Cloud ou app local | Local e SSH via herdr-core |
| Modelo | Alguns multi-provider; Grok Bot vinculado ao ecossistema Grok | Qualquer CLI compativel |
| Controle | Aprovacao dentro do chat ou dependente do engine | Fila humana central, auditavel e scriptavel |
| Resultado | Conversa e arquivos soltos | Contrato de saida: resumo, diff, logs e checks |
| Multimaquina | Presente em alguns | Nativo desde o MVP |
| Dependencia de nuvem | Forte em agentes.chat e Grok Bot | Nenhuma para o MVP |

### Fora do escopo

Nao construir no MVP: chat de equipe, wiki, Drive, Slack/Teams, marketplace amplo, voz, reunioes, billing cloud ou automacao irrestrita.

## 3. Naming da metafora

Produto: **Sheeps**. Binario canonico proposto: **`sheep`**, no singular, para uma CLI natural.

| Termo | Significado | Uso |
|---|---|---|
| **Pastor** | Operador humano | “O pastor aprova ou recusa.” |
| **Rebanho** | Conjunto de ovelhas | `sheep ls` mostra o rebanho. |
| **Ovelha** | Agente persistente: terminal + papel + cerca + pasto | “A ovelha `reviewer` esta trabalhando.” |
| **Pasto** | Repositorio ou diretorio permitido | `sheep pasture add ~/dev/api` |
| **Cerca** | Politica de acesso e acoes | Modos `read`, `write`, `act`. |
| **Portao** | Confirmacao humana | Fila `sheep approvals`. |
| **Marca** | Template reutilizavel | `sheep template add reviewer`. |
| **Rastro** | Registro de execucao | Recebido por `sheep result`. |
| **Sino** | Notificacao | `sheep bell on`. |

Evitar termos como “matar” ou “abater” para operacoes destrutivas. Usar `stop`, `archive`, `dismiss`.

## 4. Personas e jobs-to-be-done

### Personas priorizadas

| Persona | Situacao | Necessidade | Primeiro sucesso |
|---|---|---|---|
| **Pastor solo — dev senior** | 2–5 agentes em varios repos | Paralelizar sem perder contexto nem confianca | Duas revisoes independentes do mesmo diff |
| **Tech lead de microtime** | Review e fixes frequentes | Separar quem escreve de quem verifica | Fix com testes e reviewer independente |
| **SRE/platform** | Laptop + servidor remoto | Diagnosticar sem risco e segurar mudancas | Incidente com rollback bloqueado no portao |

**Nao e persona do MVP:** equipe nao tecnica que quer Slack com agentes e nao deseja usar terminal.

### Jobs-to-be-done

| Job | Resultado esperado | Superficie |
|---|---|---|
| Rodar varios agentes sem babysitting | Saber quem trabalha, quem terminou e quem precisa de mim | `ls`, `watch`, estados |
| Revisar codigo em paralelo | Achados com arquivo, linha e evidencia | Template `reviewer` |
| Corrigir com verificacao | Patch, testes e review antes do push | `fixer` + `test-runner` + `reviewer` |
| Trabalhar em maquina remota | Mesmo rebanho via SSH | `machine add` |
| Executar trabalho recorrente | Digest silencioso quando nao ha novidade | `routine` |
| Impedir efeitos irreversiveis | Aprovar acao exata, nao intencao generica | `approvals` |
| Reutilizar um processo que funcionou | Template versionado com cerca e saida | `template` |
| Recuperar depois de desconexao | Agente continua; resultado nao se perde | herdr-core + rastro |

## 5. CLI proposta

### Comandos

| Grupo | Comandos |
|---|---|
| Contexto | `sheep init`, `sheep doctor`, `sheep machine add`, `sheep pasture add` |
| Rebanho | `sheep ls`, `sheep new`, `sheep send`, `sheep show`, `sheep result`, `sheep accept`, `sheep archive` |
| Operacao | `sheep logs`, `sheep attach`, `sheep wait`, `sheep stop` |
| Delegacao | `sheep handoff <ovelha> --to <template> --with <artefato>` |
| Portoes | `sheep approvals`, `sheep approve <id>`, `sheep deny <id> --reason ...` |
| Cerca | `sheep fence show`, `sheep fence set`, `sheep grants list`, `sheep grants revoke` |
| Reutilizacao | `sheep template ls/show/add`, `sheep routine add/ls/runs`, `sheep bell` |

Exemplos de criacao:

- `sheep new reviewer --from reviewer --in .`
- `sheep new fix --from fixer --on box --in ~/dev/api`
- `sheep routine add morning --from watchdog --cron "0 9 * * 1-5"`

### Contrato de interface

- `sheep` sem argumentos abre uma visao compacta do rebanho.
- `--json` sempre disponivel para automacao e agentes.
- `--plain` remove ANSI; `NO_COLOR` respeitado.
- IDs estaveis para ovelhas, runs, gates e artefatos.
- Exit codes: `0` sucesso, `2` uso invalido, `3` aguardando humano, `4` falha, `5` timeout.
- `sheep wait` aguarda estado, nao texto na tela.
- `sheep attach` e a escape hatch para o terminal real; nao e o fluxo principal.

### UX de terminal

Visao padrao em ate 80 colunas:

```text
SHEEPS  laptop + box                     2 working · 1 gate · 2 ready
STATE   SHEEP       JOB                    AGE   NEXT
[!]     fix         login timeout         08m   approve push
[~]     review-a    review current diff   02m   —
[✓]     test        auth suite            11m   accept result
```

Regras:

- gates no topo, ordenados por expiracao;
- estado sempre com texto, nao apenas cor ou spinner;
- `unknown` nunca aparece como sucesso;
- nada atualiza a tela de forma agressiva nem rouba input;
- caminhos longos sao encurtados; `show` traz o detalhe completo;
- notificacao nunca substitui a fila de aprovacoes.

Exemplo de portao:

```text
GATE 7 · fix@box · pasto api
Acao: git push origin fix/login-timeout
Motivo: 12 testes passaram; diff pronto para review
Escopo: branch fix/login-timeout · expira em 10 min
[a] uma vez   [r] neste run   [d] negar
```

## 6. Jornadas principais

### A. Revisao paralela

1. Pastor cria duas ovelhas `reviewer` no mesmo pasto.
2. Envia o diff atual para ambas.
3. `sheep ls` mostra `working`.
4. Cada uma gera `review.md` com severidade, `arquivo:linha` e justificativa.
5. Pastor compara resultados e usa `sheep accept` na revisao escolhida.

**Criterio:** nenhuma ovelha edita arquivos; ambas produzem contrato de saida.

### B. Fix com verificacao

1. `fixer` recebe bug reproduzivel.
2. Edita apenas o pasto, roda testes e gera `diff.patch` + `tests.log`.
3. Tenta fazer push: estado `waiting_gate`.
4. Pastor aprova o push exato.
5. `reviewer` independente examina o diff.
6. Resultado final contem patch, testes, achados do review e proximos passos.

**Criterio:** quem escreve nao aprova o proprio trabalho; merge continua sempre humano.

### C. Incidente remoto

1. Servidor entra por `sheep machine add`.
2. `watchdog` detecta erro novo e cria um run de `incident`.
3. Agente coleta logs, timeline e hipoteses sem alterar producao.
4. Rollback proposto vira gate com comando, motivo e impacto.
5. Pastor aprova uma vez; execucao e resultado entram no rastro.
6. Um rascunho de postmortem fica pronto para revisao.

### D. Digest recorrente

1. Pastor cria rotina `watchdog` para dias uteis.
2. Sem novidade: silencio e recibo `nothing_new`.
3. Com novidade: resumo curto, links e evidencia.
4. Rotinas nunca se sobrepoem; execucao perdida e explicitamente registrada.

## 7. Estados

Separar **estado do runtime**, **estado do run** e **estado do gate**.

### Runtime da ovelha

`starting` → `working` → `blocked` / `done` / `idle` / `failed` / `unknown`

- `blocked`: pergunta, login ou aprovacao detectada.
- `done`: conclusao ainda nao vista.
- `idle`: pronta para input.
- `unknown`: agente presente, estado nao confiavel.
- `lost`: terminal ou processo desapareceu.

O Sheeps deve **fixar a conclusao no nivel do run**, porque o Herdr pode marcar `done` como visto e exibir `idle`.

### Estado do run

`queued` → `running` → `waiting_gate` / `waiting_input` / `verifying` → `ready` → `accepted`

Falhas: `failed`, `cancelled`, `timed_out`.

### Estado do gate

`pending` → `approved_once` / `approved_run` / `denied` / `expired` / `superseded`

**Regra:** `blocked` nao e sinonimo de aprovacao. Se o motivo nao for classificavel, mostrar “inspecionar”, nunca oferecer aprovacao automatica.

## 8. Catalogo e templates

### Contrato de todo template

- nome, descricao e versao;
- comando/engine e modelo padrao;
- pasto permitido e perfil de cerca;
- ferramentas e credenciais necessarias;
- criterio de readiness;
- entradas esperadas;
- saidas obrigatorias;
- checks de aceitacao;
- limites de tempo e custo;
- acoes que exigem gate.

### Catalogo inicial

| Template | Funcao | Saida | Gate |
|---|---|---|---|
| `reviewer` | Review read-only | `review.md` | Nenhum |
| `test-runner` | Rodar checks allowlisted | `tests.log` + resumo | Comandos fora da allowlist |
| `fixer` | Corrigir no pasto | `diff.patch` + testes | Push, merge e externos |
| `watchdog` | Monitorar e resumir | Digest ou `nothing_new` | Nenhum no modo leitura |
| `incident` | Diagnosticar incidente | Timeline + evidencia + plano | Qualquer mudanca |
| `repo-scout` | Mapear repositorio | Arquitetura + duvidas | Nenhum |
| `release-drafter` | Rascunhar release notes | `release-notes.md` | Publicacao |

**MVP proposto:** os cinco primeiros. Os demais entram depois.

### Governanca do catalogo

- tiers: `official`, `local`, `community`;
- instalacao sempre com preview e versao fixada;
- template nao pode ampliar a propria cerca silenciosamente;
- nenhum script de instalacao e executado automaticamente;
- templates existentes do `hc` podem ser importados, mas comecam como nao confiaveis e exigem revisao.

## 9. Permissoes e confirmacoes humanas

### Limite importante

A cerca do Sheeps e uma **politica de orquestracao**, nao um sandbox. Como o herdr-core roda comandos com o acesso do usuario, um shell arbitrario pode contornar regras simples.

Para isolamento real:

- container/devcontainer para codigo nao confiavel;
- usuario Unix separado por agente em servidor;
- VM para trabalho de maior risco;
- montagens read-only e rede restrita quando necessario.

Sem isolamento, a interface deve dizer **“sessao local confiavel”**, nao “segura”.

### Perfis de cerca

| Perfil | Permitido |
|---|---|
| `read` | Leitura e checks allowlisted; sem escrita ou efeito externo |
| `write` | Escrita apenas no pasto; sem push, publish ou deploy |
| `act` | `write` + acoes externas de baixo risco allowlisted |
| `unrestricted` | Fora do MVP; exige confirmacao explicita e aviso forte |

### Gates obrigatorios

Nunca podem virar “aprovar sempre”:

- merge, deploy e rollback;
- publicar, enviar ou compartilhar externamente;
- pagar ou contratar;
- excluir dados sensiveis;
- `sudo`, instalacao global ou elevacao de privilegio;
- criar ou alterar permissoes de agentes;
- alterar a propria cerca, template ou rotina para escapar de um gate.

Aprovacao por padrao:

- uma acao exata, com valores exatos;
- expiracao curta;
- mudanca em branch, comando, arquivo ou destino invalida a aprovacao;
- padroes reutilizaveis so para familia de baixo risco, como rodar testes ou formatar dentro do pasto;
- agente nao aprova gate de outro agente;
- filho nao herda mais permissao que o pai;
- negativa com motivo volta como contexto para o agente.

Cada gate deve registrar: quem pediu, quem aprovou, acao exata, motivo, expiracao, artefatos afetados e resultado.

## 10. Onboarding

> **Atualizacao de 25/11/2026:** o fluxo com capataz descrito em [onboarding e capataz](onboarding-capataz.md) e o primeiro incremento pos-MVP (fase F0). O MVP pode usar `sheep init --no-capataz` e manter a primeira ovelha `reviewer`. Todo texto visivel e nome de exibicao de usuario, bot, canal e pasto e minusculo; o capataz padrao se chama `bento`. Mutacoes amplas so sao liberadas apos o gate de seguranca/testes da fase F3.

Meta: **primeiro resultado util em ate 5 minutos**, sem conta cloud.

1. **`sheep init` / `doctor`**
   - detecta `hc`, Git, CLIs instalados e disponibilidade de isolamento;
   - nao pede API key nem abre browser.

2. **Escolher um engine existente**
   - Claude Code, Codex ou OpenCode;
   - se faltar login, anexa ao terminal para o humano autenticar.

3. **Criar um pasto**
   - normalmente o repositorio atual.

4. **Primeira ovelha**
   - `reviewer` em modo `read`;
   - tarefa pequena e real: revisar o diff atual.

5. **Primeiro artefato**
   - `review.md` com achados e evidencia;
   - pastor aprende `ls`, `result` e `attach`.

6. **Primeiro portao**
   - criar `fixer`, corrigir, testar e tentar push;
   - aprender a aprovar a acao exata.

7. **Reutilizacao**
   - salvar o papel como template;
   - opcionalmente criar uma rotina.

### Falhas esperadas

- **`hc` ausente:** instrucao unica de instalacao e `doctor` novamente.
- **CLI nao autenticado:** estado `waiting_input`, sem loop de retry.
- **Maquina offline:** nada e transferido para outra maquina sem consentimento.
- **Estado desconhecido:** mostrar terminal, nao inferir sucesso.
- **Reboot:** exibir o que foi restaurado, o que precisa de resume manual e o que falhou.

## 11. MVP e criterios de sucesso

### Incluido

- TUI interativa e CLI sobre herdr-core.
- Linux e macOS; SSH para maquinas remotas.
- Rebanho, pastos, templates, attach e eventos.
- Tres engines validados.
- Aprovacoes, cerca, grants e rastro auditavel.
- Contratos de resultado e checks.
- Cinco templates oficiais.
- Rotinas locais por horario, sem sobreposicao.
- Saida humana, `--plain` e `--json`.

### Excluido

- interface web/chat;
- wiki, Drive e colaboracao humana;
- eventos/webhooks complexos;
- cloud gerenciado;
- marketplace aberto;
- Windows como plataforma suportada;
- sandbox proprio;
- autonomia para producao.

### Criterios de aceitacao do MVP

| Area | Meta proposta |
|---|---|
| Ativacao | p50 ate primeiro artefato <= 5 min; p90 <= 10 min |
| Multiagente | >= 60% criam uma segunda ovelha na primeira sessao |
| Resultado | >= 90% dos runs concluidos tem artefato + checks |
| Seguranca | 100% das acoes de alto risco bloqueadas nos testes E2E |
| Confianca | Nenhum run `unknown` tratado como sucesso |
| Persistencia | 100% dos processos sobrevivem ao detach nos cenarios testados |
| Idempotencia | Zero execucao duplicada apos timeout ou retry |
| Status | >= 95% de acerto nos engines suportados |
| Interrupcoes | >= 80% dos gates trazem acao, motivo e escopo claros |
| Retencao | >= 35% dos usuarios ativos na semana 4 |
| Uso recorrente | >= 40% dos ativos semanais usam rotina ou multiplos agentes |

Numeros sao **hipoteses para calibrar no beta**, nao benchmarks observados.

## 12. Riscos e decisoes pragmaticas

1. **Seguranca:** o maior risco e anunciar “permissoes” sem isolamento real. A cerca precisa ser descrita como guardrail.
2. **Estado:** deteccao de agentes pode errar; `unknown` deve ser conservador.
3. **Abstracao:** CLIs diferem. `attach` e `hc` evitam que o Sheeps vire um harness fechado.
4. **Confirmacao em excesso:** gates demais destroem o valor. Permitir padroes so para acoes de baixo risco.
5. **Escopo:** resistir a transformar a CLI em outro chat de equipe.
6. **Naming:** a metafora deve ajudar a explicar estados, nao criar vocabulario adicional em cada comando.

**Decisao recomendada:** lancar como uma CLI local, open source e estreita, que resolve muito bem “varios agentes, uma fila humana, resultados verificaveis”. Chat, nuvem e colaboracao vem depois, se o rebanho provar valor.
