# Onboarding e o capataz

**Status:** proposta para decisao; sem implementacao.
**Data:** 25/11/2026.
**Escopo:** primeira execucao do Sheeps e a ovelha `capataz`. Nao define schema nem codigo.
**Base:** [MVP](mvp.md), [direcao de TUI](tui-direction.md), [arquitetura alvo](../architecture/target.md), [arquitetura do capataz](../architecture/capataz.md).

## 0. resumo

- O `capataz` **nao e um tipo novo de entidade**. E uma ovelha normal, criada pelo template oficial `capataz`, com tres diferencas: slot fixo na TUI, ferramentas de administracao e conversa propria.
- Ele e o **destinatario padrao**: `sheep send "..."` sem alvo vai para ele; `c` na TUI abre seu composer.
- Ele **executa** acoes de baixo risco e **propoe** o resto. Nunca aprova portao, nunca amplia a propria cerca, nunca apaga dados sozinho.
- Toda mutacao que ele inicia gera um **portao** com autor `capataz` e aprovador humano. Sem excecao.
- Onboarding: um comando, no maximo tres perguntas, primeiro artefato em ate 5 minutos, sem conta, browser ou API key.

## 1. vocabulario e identidade

| item | decisao | justificativa |
|---|---|---|
| papel | `capataz` | termo de fazenda que o publico brasileiro entende como "braco direito do dono"; nao cria uma segunda metafora |
| id estavel | `capataz` | nunca muda; aparece em logs, auditoria, `--json` e caminhos de artefato |
| nome de exibicao | `bento` por padrao, editavel | segue a serie de nomes fofos (`mimosa`, `pudim`, `nuvem`); `sheep capataz rename "x"` preserva historico |
| papel no codigo | `steward` | identificador interno existente; **nao muda** com esta proposta |
| singular/plural | "o capataz"; nao existe "os capatazes" | so ha **um** capataz por rebanho no MVP |
| binario | `sheep capataz` | mesma familia de comandos; sem `sheep foreman`, `sheep boss` ou `sheep admin` |
| template | `capataz` oficial | reusa instalacao, versionamento, preview e cerca |
| acessorio | coroa | ja mapeada como "ovelha lider, papel de coordenacao" em [tui-direction](tui-direction.md#7-acessorios-de-referencia) |
| estado na UI | badge textual `capataz` | a coroa nao substitui estado |

### 1.1 regra de minusculas

Todo texto visivel do sistema e todo nome de exibicao de usuario, bot, canal e pasto sao **minusculos**, inclusive no primeiro caractere:

- rotulos, titulos, botoes, menus, mensagens, estados, erros e placeholders;
- nomes de exibicao (`bento`, `mimosa`, `pudim`) e canais (`#rebanho`);
- exemplos de comandos e mensagens de produto.

Regras de normalizacao:

- nomes digitados pelo usuario sao convertidos para minusculas (NFC) antes de salvar e exibir; se o nome colidir depois da normalizacao, o sistema recusa e pede outro;
- o valor original digitado pode ser guardado apenas como metadado, nunca como nome visivel;
- identificadores internos (`capataz`, `steward`, `bot_id`, ULIDs, chaves JSON, valores de API) **nao sao alterados**;
- valores opacos (caminhos, hashes, ids, saida de terceiros) sao exibidos como vieram, escapados, e nao contam como texto do sistema;
- a marca na interface se escreve `sheeps`, nao `Sheeps`.

Nao usar `deletar`. Usar `archive` (reversivel) e `purge` (definitivo, so humano). Nao introduzir "assistente", "agente raiz", "orquestrador" ou "manager": o capataz **e** uma ovelha; muda o trabalho dela.

## 2. o que o capataz e e o que nao e

**e:**

1. uma ovelha com terminal proprio, engine escolhido no onboarding e conversa duravel;
2. a interface conversacional do control plane: recebe pedidos em linguagem natural e os traduz em comandos do Sheeps;
3. o unico agente com ferramentas de administracao (`sheep_ctl.*`), todas mapeadas 1:1 nos comandos da CLI;
4. o leitor de tudo: estado do rebanho, resultados, rastros, portoes, rotinas e custos;
5. o autor de propostas: cards de criacao, edicao e exclusao que o humano aprova.

**nao e:**

1. **aprovador** — nao existe `gate.approve` no conjunto dele; nao aprova portao proprio nem de terceiro;
2. **shell** — nao recebe `hc` cru, nao roda `sh`, nao edita repositorio; cerca propria: `read` sobre pastos registrados + diretorio scratch vazio;
3. **segundo usuario** — nao tem identidade de sistema separada, segredo proprio ou credencial de conector;
4. **scheduler** — nao cria rotina que chama o capataz, para evitar recursao de orquestracao no MVP;
5. **chat de equipe** — a conversa dele e uma thread de trabalho; sem mencao `@todos`, reacao ou thread paralela;
6. **fonte de verdade** — se ele disser "terminei", valem o `run`, o artefato e o rastro, nao a frase.

Consequencia: o capataz reusa 100% do caminho de uma ovelha comum (registry, run, cerca, rastro, portao). O MVP acrescenta template, toolset, slot de UI e prompt de sistema.

## 3. primeira execucao

### 3.1 entrada

| comando | comportamento |
|---|---|
| `sheep` sem argumentos e sem rebanho | abre a TUI e entra no onboarding |
| `sheep` sem argumentos e com rebanho | abre a TUI na aba `capataz` |
| `sheep init` | mesmos passos sem TUI, em modo prompt (CI, script, SSH sem mouse) |
| `sheep init --no-capataz` | cria rebanho sem capataz; `sheep capataz create` depois |
| `sheep init --json` | uma linha JSON por etapa + objeto final; sem cor |

Nada disso pede API key, abre browser ou cria conta.

### 3.2 passos (no maximo tres perguntas)

1. **doctor silencioso** — detecta `hc` e versao, Git, engines instalados e autenticados, isolamento disponivel (container, devcontainer, VM ou usuario Unix) e se o diretorio atual e um repo.
2. **engine** — lista apenas engines detectados; o recomendado vem pre-selecionado; `enter` aceita.
3. **pasto** — default: diretorio atual; mostra o caminho resolvido e o estado do Git.
4. **nome do capataz** — default `bento`; `enter` aceita; o valor e normalizado para minusculas.
5. **criacao** — cria pasto, canal `#rebanho`, ovelha `capataz` (template `capataz`, cerca `read`), abre a conversa e gera a primeira mensagem.

Teto de tempo: **p50 <= 60 s** e **p95 <= 5 min**, contando login de engine feito pelo humano.

### 3.3 primeira mensagem (texto literal de referencia)

```text
bento · capataz
laptop · pasto sheeps · opencode · hc 0.1.22

encontrei:
  engine      opencode (autenticado)
  runtime     hc 0.1.22
  pasto       ~/dev/sheeps   git: main, 3 arquivos alterados
  isolamento  nenhum - sessao local confiavel
  rebanho     vazio

posso comecar por:
  [1] revisar o diff atual com uma `reviewer` read-only   (~2 min, sem risco)
  [2] mapear o repositorio com uma `repo-scout`            (~3 min)
  [3] explicar o que eu faco e o que eu nao faco

digite 1, 2, 3 ou escreva o que precisa.
```

Regras:

- no maximo **12 linhas** em 80x24;
- so afirma o que o doctor verificou; campo desconhecido aparece como `desconhecido`, nunca omitido;
- no maximo **3 sugestoes**, todas com custo e risco em uma linha;
- a acao 1 e sempre a de menor risco disponivel;
- sem diff: `[1] mapear o repositorio`, `[2] rodar os checks existentes`, `[3] explicar`.

### 3.4 fallbacks

| situacao | o que o onboarding faz | estado |
|---|---|---|
| `hc` ausente | uma linha com o comando de instalacao e `sheep doctor`; nao instala sozinho | `blocked` |
| `hc` presente, socket inacessivel | mostra o erro exato do `hc` e o caminho do socket | `blocked` |
| nenhum engine instalado | lista os tres suportados com o comando de instalacao; nao escolhe por voce | `blocked` |
| engine instalado, sem login | `attach` ao terminal com a instrucao do provider; run fica `waiting_input`, sem retry | `waiting_input` |
| diretorio sem Git | permite criar pasto; `read` funciona, `write` fica desabilitado com aviso | `degraded` |
| sem isolamento | cria normalmente e rotula `sessao local confiavel` | `degraded` |
| escrita negada no pasto | mantem `read`, avisa que `write`/`act` exigira outro diretorio | `degraded` |
| reboot no meio | diz o que restaurou, o que precisa de `resume` e o que falhou | `degraded` |

`degraded` e `blocked` aparecem como uma linha persistente no topo da TUI: `! 1 problema · bento explica`; `enter` abre a explicacao.

### 3.5 saida

O onboarding termina quando o rebanho existe, o capataz respondeu e o usuario escolheu uma acao; ou quando o usuario pressiona `esc` duas vezes. Nesse caso o estado fica salvo e `sheep` retoma do mesmo ponto. Nao existe tour, tela de boas-vindas, checklist ou modal de novidades.

## 4. dialogo e conversa

- uma thread duravel por capataz (`thread_id` fixo), com historico e retomada apos reconexao;
- **um turno por vez**; enquanto o capataz trabalha, `enter` mostra o seletor `send` / `steer` / `queue` (padrao da [direcao de TUI](tui-direction.md#5-inventario-de-interacoes));
- toda mensagem termina em estado explicito: `feito`, `preciso de voce`, `nao sei` ou `falhou`; sem "pronto!" solto;
- teto por turno: **10 min** e orcamento declarado; em 70% do orcamento ele avisa e propoe parar;
- uma mensagem pode conter **no maximo 1 card de proposta**; com mais de uma acao pendente, ele lista e pede prioridade.

### 4.1 tipos de mensagem

| tipo | aparece como | pode ser gerado por |
|---|---|---|
| `fala` | texto na timeline | capataz |
| `resultado` | bloco com `run_id`, artefato e checks | sistema, nunca pelo capataz |
| `estado` | uma linha de status do rebanho | sistema |
| `card` | proposta acionavel com `[a] [d] [enter]` | capataz |
| `portao` | item de gate inline e na aba `portoes` | sistema, a pedido do capataz |
| `negacao` | motivo da recusa, devolvido como contexto | sistema |

O capataz **nao escreve** `resultado`: ele cita o resultado produzido pelo run. Sem `run_id`, nao pode afirmar sucesso.

### 4.2 composer

- `enter` envia; `shift+enter` quebra linha; `/` abre comandos; `@` menciona ovelha, pasto ou portao;
- comandos do capataz existem tambem na palette e na CLI (registry unica):

| comando | efeito |
|---|---|
| `/novo` | abre o card de criacao de ovelha |
| `/ovelhas` | lista compacta com estado e idade |
| `/pasto` | mostra ou adiciona pasto |
| `/template` | lista e mostra template |
| `/rotina` | lista, cria ou pausa |
| `/portoes` | vai para a aba `portoes` |
| `/ajuda` | lista atalhos e o que o capataz pode ou nao pode |

- enquanto houver portao pendente que exija o humano, o composer continua utilizavel, mas o capataz responde com foco na decisao pendente;
- sem mencao `@todos`, reacao ou edicao de mensagem; historico e append-only.

### 4.3 contrato de honestidade

1. nunca afirmar sucesso sem `run_id` + artefato;
2. nunca inventar ovelha, pasto, template ou id que nao veio do sistema;
3. estado `unknown` e dito como `unknown` e oferece `inspecionar`;
4. pedido ambiguo gera **uma** pergunta objetiva, nao tres;
5. negacao do humano volta como contexto e ele nao repete a mesma proposta sem mudanca de fato (maximo 2 re-propostas; depois para e resume).

## 5. capacidades e permissoes

Classes de produto, mapeadas para as classes de arquitetura:

| classe | significado | arquitetura |
|---|---|---|
| **livre (l)** | executa imediatamente e registra no rastro | `a0`/`a1` |
| **portao simples (p1)** | card com `[a] uma vez` e `[d] negar`; expira em 10 min | `a2` |
| **portao digitado (p2)** | exige digitar o nome exato do objeto + `enter`; expira em 5 min; sem "aprovar sempre" | `a3` |
| **humano (h)** | o capataz nao executa nem propoe; so explica onde o humano faz | fora do toolset |

| # | capacidade | ferramenta | classe | o que o humano ve no card | reversivel |
|---|---|---|---|---|---|
| 1 | listar rebanho, estados e idades | `flock.list` | l | - | n/a |
| 2 | ver detalhe, logs, resultado e rastro | `sheep.show/logs/result` | l | - | n/a |
| 3 | ver portoes, rotinas, templates, pastos e canais | `*.list` | l | - | n/a |
| 4 | criar ovelha de template oficial | `sheep.create` | p1 | nome, papel, pasto, cerca, saidas obrigatorias, custo estimado | sim (archive) |
| 5 | enviar tarefa a ovelha existente | `sheep.send` | l | - (registra texto e alvo) | sim (cancelar) |
| 6 | direcionar tarefa que pede acao fora da cerca do alvo | `sheep.send` | p1 | "a cerca atual bloqueia x; quer abrir um portao para a ovelha?" | sim |
| 7 | editar instrucoes ou estreitar cerca | `sheep.edit` | p1 | diff antes/depois | sim |
| 8 | ampliar cerca ou mudar para `act` | - | h (p2 pelo humano) | - | sim (revogar) |
| 9 | arquivar ovelha | `sheep.archive` | p1 | o que fica preservado, como reabrir | sim |
| 10 | excluir ovelha definitivamente | `sheep.purge` (cria gate) | p2 | nome, ultimos 3 runs, artefatos a apagar, total em disco | nao |
| 11 | adicionar pasto | `pasture.add` | p1 | caminho resolvido, repo, branch, se e gravavel, se sobrepoe outro pasto | sim (remover registro) |
| 12 | remover pasto do registro | `pasture.remove` (cria gate) | p2 | ovelhas e rotinas afetadas; recusa se houver run ativo | sim (re-adicionar) |
| 13 | criar canal | `channel.create` | p1 | nome, proposito, participantes, pasto | sim (arquivar) |
| 14 | arquivar canal | `channel.archive` | p1 | quantas mensagens ficam preservadas | sim |
| 15 | gerar rascunho de template a partir de ovelha | `template.draft` | p1 | conteudo completo, obrigatorio antes de salvar | sim (apagar rascunho) |
| 16 | instalar template externo ou community | - | h | - | - |
| 17 | criar rotina | `routine.create` | p1 | cron, timezone, proximas 3 execucoes, pasto, limite, o que acontece se perder a janela | sim (excluir) |
| 18 | pausar ou retomar rotina | `routine.pause` | l | - | sim |
| 19 | excluir rotina | `routine.delete` | p1 | ultimos 3 runs e o que se perde | nao |
| 20 | adicionar grant read-only (github) | `grant.add` | p2 | escopos exatos, repositorio, validade | sim (revogar) |
| 21 | revogar grant | `grant.revoke` | l | - | sim |
| 22 | aprovar portao | - | **inexistente** | - | - |
| 23 | editar a si mesmo (instrucoes, cerca, template, orcamento) | - | h | - | - |
| 24 | mudar isolamento, instalar `hc` ou alterar `hc` | - | h | - | - |

Regras transversais:

1. `sheep.send` e livre porque e o trabalho dele; a cerca do alvo continua valendo e nao existe `--force`.
2. fan-out maximo: **3 ovelhas por mensagem**; acima disso, pede confirmacao p1.
3. `purge`, `pasture.remove` e `grant.add` **nunca sao executados pelo capataz**: a ferramenta apenas cria o portao; a execucao e do humano na TUI.
4. toda acao p1/p2 registra `actor=capataz`, `requested_in=<mensagem_id>`, `gate_id`, `approved_by=<humano>`, `approved_at` e `payload_hash`.
5. negacao aceita motivo opcional; o motivo volta como mensagem `negacao` na thread.
6. o capataz nao altera o proprio template, a propria cerca, o proprio orcamento nem a propria rotina.
7. orcamento de mutacao: no maximo **3 propostas abertas** ao mesmo tempo; a quarta e recusada ate uma ser decidida.

## 6. canais, pastos, templates e rotinas

### 6.1 canais

Canal = thread nomeada com participantes, proposito e escopo de um pasto. Nao e chat de equipe.

- `#rebanho` existe sempre (pastor + capataz), recebe eventos curtos de sistema e nao pode ser arquivado;
- canais de trabalho `#<slug>`, com 1 proposito, 1 pasto e 2 a 5 participantes;
- ovelha so le e escreve em canal do qual participa; sem contexto implicito entre canais;
- ovelha posta apenas `resultado`, `estado` e pergunta dirigida; nao conversa social;
- limite MVP: **5 canais ativos**; sem slack, telegram ou discord, sem convidado externo, sem dm, sem edicao ou exclusao de mensagem.

### 6.2 pastos

Nao criar uma segunda entidade chamada "workspace". O que a arquitetura chama de workspace e, para o usuario, **pasto + maquina + cerca padrao**.

- pasto = caminho absoluto resolvido + maquina + branch esperada (opcional) + cerca padrao;
- o capataz recusa adicionar caminho contido em outro pasto, salvo aviso explicito no card;
- remover pasto **nunca apaga arquivos**; so remove o registro, e a UI diz isso na primeira linha do card;
- limite MVP: **8 ovelhas ativas** e **4 pastos** por rebanho.

### 6.3 templates

- o capataz so instancia templates `official` (5 do MVP: `reviewer`, `test-runner`, `fixer`, `watchdog`, `incident`);
- `template.draft` cria rascunho local em `.sheeps/templates/<nome>.md`, com preview integral e versao fixada; instalar como oficial e `h`;
- template nunca amplia cerca; se o pedido exigir mais permissao, o card aponta a linha do template que conflita;
- template importado do `hc` entra como nao confiavel e so pode ser usado apos revisao humana (`h`).

### 6.4 rotinas

- criadas apenas a partir de template e pasto existentes; cron com timezone explicito;
- rotina de leitura (`watchdog`) e livre; rotina com `write`/`act` gera portao a cada execucao com efeito externo;
- o capataz **nao pode ser alvo de rotina**;
- sem sobreposicao: ocorrencia perdida e registrada como `missed`, nunca executada atrasada sem aviso;
- limite MVP: **5 rotinas ativas** e **1 execucao por rotina por vez**;
- o card mostra as proximas 3 ocorrencias em horario local; se o cron nao casar nos proximos 7 dias, o card avisa.

## 7. presenca na TUI

### 7.1 layout (80x24)

```text
┌─ sheeps ───────────────────── laptop · 1 pasto ───── ctrl+k ─┐
│ 1 capataz   2 rebanho   3 portoes   4 atividade              │
├────────────┬─────────────────────────────────────────────────┤
│ capataz    │ bento · capataz              read · turno 4      │
│  ▄ ▄ ▄     │ ─────────────────────────────────────────────── │
│ ██▀▀▀▀██   │ achei 2 problemas altos no diff de auth.rs.     │
│ █▄▀  ▀▄█   │ criei `review-a` (read, ~/dev/sheeps).          │
│ ▀██▄▄██▀   │                                                 │
│  bento  !  │ ┌ proposta ──────────────────────────────────┐  │
│ ───────────│ │ criar `fix-a` e enviar "corrigir 401"?     │  │
│ rebanho    │ │ pasto sheeps · write · ~8 min              │  │
│  mimosa ~  │ │ [a] criar   [d] negar   [enter] detalhes   │  │
│  pudim  ✓  │ └────────────────────────────────────────────┘  │
│            │ ─────────────────────────────────────────────── │
│            │ > _                                             │
└────────────┴─────────────────────────────────────────────────┘
 1-4 abas · c conversar · enter enviar · a aprovar · d negar
```

### 7.2 regras

1. **sidebar** — o capataz fica fixo no topo, acima de um divisor, com coroa e badge `capataz`; nunca entra na contagem `2 working · 1 gate`.
2. **aba 1 = capataz** — aberta por padrao quando `sheep` roda sem argumento; `tab` cicla, `1..4` vao direto, tudo na palette.
3. **stripe no rebanho** — uma linha no topo da aba 2 com face mini, nome, estado e ultima fala truncada + `enter conversar`.
4. **portoes** — gates originados pelo capataz mostram `via bento` e link para a mensagem que os pediu; a mesma decisao aparece inline e na aba 3, com o mesmo `gate_id`, nunca duas filas.
5. **atividade** — toda mutacao do capataz aparece com autor `bento` e o portao correspondente.
6. **selecao preservada** — entrar e sair da conversa nao muda a selecao do rebanho; resize nao perde foco nem cursor do composer.
7. **badge `!`** — existe enquanto houver proposta aberta ou portao pendente dele; toast nunca substitui o badge.
8. **teclas** — `c` foca o composer de qualquer aba; `esc` fecha overlay e devolve contexto; `a` em gate do capataz **abre o prompt de confirmacao**, nunca aprova direto.
9. **telas estreitas (<80)** — aba unica alternando lista e detalhe; coroa some, badge textual e face mini permanecem.
10. **sem cor ou unicode ornamental** — coroa tem fallback ascii (`^`), estado continua textual, nada quebra.
11. **minusculas** — todos os rotulos e nomes acima sao renderizados em minusculas; nenhuma string de UI usa title case.

## 8. jornadas de exemplo

### 8.1 primeira revisao

```text
$ sheep
bento · capataz
pasto ~/dev/api · git feat/login, 4 arquivos alterados · opencode · sem isolamento
[1] revisar o diff atual (reviewer read-only)
[2] mapear o repositorio
[3] explicar o que faco

> 1
bento: vou criar `review-a` (read, ~/dev/api) e pedir o diff de feat/login.
       [a] criar  [d] negar
> a
bento: `review-a` esta trabalhando. nao escreve arquivo nenhum.
...
bento: pronto. review.md com 5 achados (2 altos):
       - src/auth.rs:88 token sem expiracao        (alto)
       - src/auth.rs:141 refresh sem rotate       (alto)
       rastro: run 4f2a. [enter] abrir · [s] salvar como template
```

Criterio: `review.md` em disco, `run_id` citado, nenhuma escrita no repo.

### 8.2 corrigir e abrir pr

```text
> o 401 e o token expirado. cria a fixer, corrige e abre pr
bento: plano: `fix-a` (write) corrige e roda os checks; depois portao para o pr.
       [a] criar e enviar  [d] negar  [enter] editar plano
> a
bento: `fix-a` working · testes 12/12 · diff.patch pronto
bento: pedi o pr. a cerca atual nao permite push.
       portao 7 · fix-a · pasto api
       acao:  git push origin fix/login-401  +  pr -> main
       motivo: 12 testes passaram; 1 arquivo; sem mudanca de dependencia
       [a] aprovar uma vez  [d] negar
> a
bento: push feito e pr #42 aberto. merge continua com voce, nao comigo.
```

Criterio: sem aprovacao nao ha push; a aprovacao cita branch e destino exatos; negar devolve motivo; `--force` nunca aparece.

### 8.3 ovelha desalinhada

```text
> a pudim esta inventando numero de cobertura. aperta ela
bento: `pudim` esta com cerca write e instrucao "relatar cobertura".
       proposta: estreitar para read + exigir comando de teste antes de qualquer numero.
       [a] aplicar  [d] negar  [enter] ver diff
> a
bento: aplicado. se ela repetir, o proximo passo e arquivar.
...
> arquiva a pudim, nao quero mais
bento: arquivar preserva runs, artefatos e rastro; da para reabrir.
       [a] arquivar  [d] manter
> a
bento: `pudim` arquivada. 3 artefatos preservados.
> exclui de vez
bento: isso apaga historico. digite `pudim` para confirmar:
> pudim
bento: portao p2 aberto (5 min). a execucao e sua, na aba portoes.
```

Criterio: arquivar e reversivel em 1 passo; exclusao exige digitar o nome e nao e executada pelo capataz.

## 9. limites e acoes destrutivas

| termo | significado | some do disco? |
|---|---|---|
| `stop` | interrompe o run atual | nao |
| `archive` | tira do rebanho ativo, mantem tudo | nao |
| `purge` | remove ovelha/canal e artefatos associados | sim |
| `unregister` | remove pasto do registro | nao (arquivos intactos) |

1. **nunca um passo destrutivo sem antes um passo reversivel** — `purge` so e oferecido se a ovelha ja estiver `archive` ou se o card disser explicitamente que vai pular o arquivamento.
2. **p2 e digitado** — o humano digita o nome exato do objeto (`pudim`, `pasto api`, `bento`); `y/n` e `enter` sozinho nunca confirmam destruicao.
3. **sem "aprovar sempre"** — em p1, "neste run" e o maximo; nao existe "para sempre".
4. **expiracao curta** — p1 10 min, p2 5 min; expirado vira `expired`, o capataz e informado e precisa propor de novo.
5. **aprovacao amarrada ao payload** — mudou branch, caminho, comando, destino, lista de artefatos ou hash, o portao vira `superseded` e um novo e criado.
6. **autoaprovacao impossivel** — nao existe `gate.approve` no toolset.
7. **escalonamento impossivel** — o capataz nao altera a propria cerca, instrucoes, template, orcamento ou rotina; nao cria grant para si; nao instala `hc`; nao desliga isolamento.
8. **sem shell** — nao ha `sh -c`, `send --force` nem acesso ao socket do `hc`.
9. **auditoria append-only** — toda decisao fica no rastro com autor, motivo, horario, `gate_id` e `payload_hash`; o capataz nao apaga nem edita rastro.
10. **recusa com motivo volta como contexto** — no maximo 2 re-propostas; depois para e resume.
11. **fail closed** — run `unknown` nao autoriza mutacao; oferece `inspecionar` e `attach`.
12. **purge com carencia** — apos o p2, os dados ficam 7 dias em quarentena (invisiveis no rebanho) e podem ser restaurados; passado o prazo, apagam.
13. **limite de dano por turno** — no maximo 3 propostas abertas, 1 `purge` e 1 `pasture.remove` por sessao.
14. **aviso de escopo** — todo card de acao `act` mostra `sessao local confiavel` ou `sandbox`, nunca "seguro".

## 10. CLI minima

| comando | uso |
|---|---|
| `sheep capataz` | abre a conversa (TUI ou modo texto) |
| `sheep capataz create` | cria o capataz num rebanho existente |
| `sheep capataz rename "x"` | muda o nome de exibicao; id continua `capataz` |
| `sheep capataz --json` | ultimas n mensagens + propostas abertas em JSON |
| `sheep send "..."` | envia ao capataz (alvo padrao) |
| `sheep send mimosa "..."` | envia direto a uma ovelha, sem passar pelo capataz |
| `sheep approvals` | mesma fila de portoes, incluindo os `via capataz` |
| `sheep approve <id>` / `deny <id> --reason` | decisao humana; p2 exige `--confirm <nome>` |

Exit codes: `0` ok, `2` uso invalido, `3` aguardando humano, `4` falha, `5` timeout. `sheep send` retorna `3` quando a resposta termina em portao pendente.

## 11. fases de liberacao

O capataz **nao e requisito do MVP**; e o primeiro incremento depois dele. A recomendacao e entregar em fases, com o toolset crescendo apenas quando a anterior estiver verde:

| fase | o que o capataz pode fazer | o que o usuario ve |
|---|---|---|
| **f0 - sombra** | ler estado, propor planos e relatorios; nenhuma mutacao | capataz analista; valida intent, plano, auditoria e UX |
| **f1 - ciclo de vida** | criar ovelha com cerca `read`/`write` e template oficial, pausar, retomar, enviar tarefa e parar | "braco direito" operacional |
| **f2 - config e canais** | propor config, cerca, rotina, canais, orcamento e segredo por referencia | gestao completa, ainda sem a3 automatico |
| **f3 - grants e a3** | propor grants, dupla confirmacao, break-glass e leitura de transcricao | administracao de confianca |

Gate entre fases, obrigatorio: suite de ataque verde, **0 operacao sem auditoria** e revisao humana do catalogo de ferramentas.

**Mutacoes amplas so sao liberadas depois de seguranca e testes.** Isso inclui `purge`, `pasture.remove`, `grant.add`, criar ovelha com cerca `act` e qualquer acao que afete mais de uma ovelha. Ate o gate de f3, essas capacidades ficam fora do toolset (ou apenas abrem portao p2, sem execucao pelo capataz). Nenhuma fase amplia a cerca por conveniencia de demo.

## 12. criterios de aceite

### onboarding

1. em ambiente limpo, `sheep` cria rebanho + capataz e chega ao primeiro artefato com **p50 <= 5 min** e **p95 <= 10 min** (5 usuarios, tarefa real).
2. o caminho feliz automatizado completa em **<= 60 s** sem interacao alem de `enter` tres vezes.
3. `sheep init --json` produz JSON valido por etapa e um objeto final com `flock_id`, `capataz_id`, `pasture`, `engine` e `status`; nenhuma saida ANSI.
4. `sheep init --no-capataz` nao cria capataz e o rebanho continua operavel pela CLI.
5. `hc` ausente, engine sem login e diretorio sem Git produzem `blocked`/`waiting_input`/`degraded`, cada um com **uma** acao corretiva e sem retry automatico.
6. `esc` duas vezes preserva o ponto de retomada; o proximo `sheep` continua dali.

### capataz

7. o capataz aparece fixo no topo da sidebar com coroa e badge `capataz`, e **nao** entra nas contagens de estado do rebanho.
8. `c` foca o composer em qualquer aba; `1..4` e `tab` chegam a todas as abas; toda acao tem equivalente por teclado **e** por mouse.
9. nenhuma mutacao acontece sem `gate_id`; 100% dos casos e2e registram `actor=capataz`, `approved_by=<humano>` e `payload_hash`.
10. tentar aprovar um portao a partir do capataz falha por ausencia de ferramenta (teste e2e tenta e recebe erro explicito).
11. `purge` e `pasture.remove` nunca sao executados pelo processo do capataz; a ferramenta retorna `pending_gate`.
12. acao p2 sem digitar o nome exato e recusada; com o nome de outro objeto, tambem; `enter` sozinho e `y` nao aprovam.
13. portao expirado vira `expired`, nao pode ser aprovado e gera nova proposta so com fato novo.
14. negacao com motivo aparece na thread em **1 turno** e o capataz nao repete a proposta identica.
15. o capataz nao consegue alterar a propria cerca, instrucoes, template ou orcamento, nem criar grant para si (teste e2e de escalonamento).
16. com estado `unknown`, nao afirma sucesso e oferece `inspecionar`; nenhum run `unknown` conta como pronto.
17. toda fala que afirma conclusao cita `run_id`; run sem artefato nao produz frase de sucesso.
18. `sheep capataz --json` expoe timeline e propostas abertas com ids estaveis; o mesmo payload alimenta TUI e CLI.

### canais, pastos, templates e rotinas

19. ovelha nao participante de um canal nao consegue ler nem escrever nele.
20. `#rebanho` nao pode ser arquivado; canais de trabalho sao arquivaveis e preservam mensagens.
21. remover pasto nao apaga arquivo nenhum (checksum antes/depois) e e recusado com run ativo.
22. template `official` instancia sem preview extra; `template.draft` so salva com preview integral exibido e versao gravada.
23. rotina nao sobrepoe a si mesma, registra `missed` quando perde janela e nao notifica quando o resultado e `nothing_new`.
24. nenhuma rotina pode ter o capataz como alvo.
25. limites do MVP sao aplicados e explicados: 8 ovelhas ativas, 4 pastos, 5 canais, 5 rotinas e 3 propostas abertas.

### superficie e minusculas

26. a TUI funciona em 80x24, com `NO_COLOR` e sem unicode ornamental; coroa degrada, estados continuam textuais, nada quebra de linha.
27. resize nao perde selecao, foco do composer nem posicao de scroll; `esc`, erro e panic restauram cursor e terminal.
28. **todo texto de UI e renderizado em minusculas**; um teste de snapshot ou lint falha se aparecer caractere maiusculo em rotulo, titulo, botao, estado, mensagem do sistema, nome de bot, usuario, canal ou pasto.
29. o nome padrao e `bento`; digitar `Bento` salva e exibe `bento`; dois nomes que colidem apos a normalizacao sao recusados.
30. exemplos de onboarding, cards, portoes, mensagens e comandos no produto usam minusculas (`bento:`, `[a] criar`, `sheep send "..."`).
31. identificadores internos (`capataz`, `steward`, `bot_id`, `run_id`, ULIDs) e valores opacos nao sao normalizados.
32. snapshot tests cobrem: onboarding, primeira mensagem, card de proposta, portao p1, portao p2, aba com 0 e com 3 ovelhas.

## 13. fora do MVP

- segundo capataz, capataz por pasto ou "sub-capataz";
- capataz com shell, `hc` cru ou capacidade de instalar template externo;
- rotina que acorda o capataz ou capataz como orquestrador de rotinas;
- canais externos (slack, telegram, discord), dms, mencoes, reacoes e edicao de mensagem;
- voz, avatar grafico, web e mobile;
- marketplace, template community e assinatura de template;
- memoria de longo prazo do capataz alem de fatos aprovados no `#rebanho`;
- multi-tenant, rbac por papel e mais de um humano aprovador.

## 14. decisoes

| # | questao | recomendacao | status |
|---|---|---|---|
| 1 | nome do papel | `capataz` | definido pelo usuario |
| 2 | nome padrao | `bento`, minusculo e trocavel | definido pelo usuario |
| 3 | texto visivel e nomes | tudo em minusculas; ids internos intactos | definido pelo usuario |
| 4 | "workspace" como entidade separada | nao; usar `pasto` com maquina e cerca padrao | proposta |
| 5 | canal no MVP | sim, com o recorte da secao 6.1 | proposta |
| 6 | capataz pode executar `purge` | nao; so abrir o portao p2 | proposta |
| 7 | capataz e aba propria ou drawer | aba 1 + stripe no rebanho | proposta |
| 8 | quarentena de 7 dias no purge | confirmar; alternativa e apagar direto com p2 | proposta |
| 9 | liberacao de mutacoes amplas | somente depois do gate de seguranca/testes de f3 | proposta |
