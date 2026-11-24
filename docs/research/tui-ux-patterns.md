# Padroes de UX observados em OpenCode e Herdr TUI

**Data:** 24/11/2026  
**Escopo:** OpenCode v2.4.1 e Herdr TUI v0.9.5. O Herdr analisado e o cliente terminal que organiza workspaces, tabs, panes e agentes — nao o `herdr-core`.  
**Metodo:** documentacao oficial, repositorios publicos e demonstracoes visuais. Nao houve teste pratico nem instalacao dos produtos.

## 1. Fatos observados

| Area | OpenCode | Herdr TUI |
|---|---|---|
| **Hierarquia visual** | Timeline ocupa a area principal; composer ancorado embaixo, com agente/modelo a esquerda e atalhos a direita. O codigo publico define sidebar direita de 42 colunas, ate 72. [O4][O5] | Sidebar esquerda e o dashboard principal: largura padrao de 26 colunas, entre 18 e 36. Acima ficam as tabs; abaixo, os panes. Workspaces e agentes aparecem em linhas compactas de duas camadas. [H1][H5][V1] |
| **Workspaces e tabs** | Tabs podem ser automaticas, sempre ligadas ou desligadas; horizontais ou verticais; por diretorio ou globais. Indicadores mostram status ou numeros. `Ctrl+Tab`, `Ctrl+1..9`, fechar e reabrir ultima aba estao documentados. [O1][O3] | Hierarquia explicita: **workspace -> tab -> pane**. Workspace representa projeto/tarefa; tab representa um layout; pane e um terminal real. Sessoes nomeadas sao namespaces separados, nao substitutos de workspaces. [H2] |
| **Agentes e sessoes** | Lista de sessoes, seletor de agentes, fixacao de sessao, navegacao entre sessoes filhas e tabs com `!`, `?`, spinner ou marcador de nao lido. [O2][O5] | Cinco estados: `blocked`, `working`, `done`, `idle`, `unknown`. O estado se propaga para pane, tab e workspace. Precedencia observada no codigo: blocked -> done/nao visto -> working -> idle/visto -> unknown. [H4][H6] |
| **Input e permissoes** | `Enter` envia; durante trabalho, direciona a sessao. `Ctrl+X Enter` enfileira. `/`, `@` e `!` abrem comandos, mencoes e shell. A permissao aparece inline e o composer deixa de aceitar contexto enquanto pendente. [O1][O5] | Modos explicitos: **terminal**, **prefix** e **navigate**. No modo terminal, as teclas vao ao pane; o prefixo evita roubar atalhos dos programas internos. [H2][H3] |
| **Palette e ajuda** | `Ctrl+P` abre palette pesquisavel com comandos da view, incluindo configuracoes; sugestoes primeiro e cada item mostra grupo/atalho. Leader padrao `Ctrl+X`, com painel which-key. [O1][O2][O5] | `Ctrl+B` e o prefixo; `prefix+?` lista bindings ativos e permite filtrar por `/`. Goto picker `prefix+g` agrupa agentes e terminais por workspace, mostra destino e oferece filtros `b/w/i/d/a`. [H3] |
| **Mouse** | Captura configuravel. Diff viewer permite clicar em arquivos/pastas e usar roda na arvore; selecao pode copiar automaticamente. [O3] | Mouse e superficie principal: clicar em pane/tab/workspace/agente, arrastar divisores, menu com botao direito, selecao por arraste, duplo clique em palavra e `Ctrl+click` em links. [H1] |
| **Scroll** | Timeline, listas e dialogos tem navegacao por linha, pagina, inicio e fim. Posicao apos enviar pode ser `bottom` ou `keep`; scrollbar opcional. [O2][O3] | Roda move tres linhas por padrao; panes tem scrollbar interativa. No Goto picker, rolar nao abre destino. Copy mode continua acompanhando output sem pausar processo. [H3][H4] |
| **Feedback** | Permissoes, estado da aba, nao lido, notificacoes e sons sao eventos distintos. Changelog v2.4.0 tornou o novo visual padrao. [O2][O6] | Toasts podem atrasar notificacao e sao suprimidos na aba ativa; ha feedback de clipboard, som por evento e notificacoes clicaveis. `Done` e acompanhado por cliente: ver em um cliente nao limpa o badge de outro. [H2][H4] |

## 2. Sintese para o Sheeps

As recomendacoes abaixo sao sinteses, nao copias literais de comportamento.

### 2.1 Tres niveis espaciais

```text
Workspace/Pasto -> Sessao/Tab -> Ovelha/Bot
```

- sidebar esquerda para navegacao;
- timeline/composer no centro;
- inspector de detalhes a direita somente sob demanda;
- telas largas: sidebar + conteudo;
- telas medias: sidebar em overlay;
- abaixo de ~80 colunas: alternar lista e detalhe em coluna unica.

### 2.2 Linhas de duas camadas

- linha primaria: ovelha, nome e estado;
- linha secundaria: workspace, tarefa/tab e idade;
- ordem estavel por workspace;
- filtro **Needs you** prioriza blocked e done sem reordenar continuamente a lista principal.

### 2.3 Estados explicitos

- `working`, `blocked`, `done`, `idle`, `unknown`;
- propagar agregacao para workspace;
- combinar **cor + forma + texto**;
- `done` so limpa apos inspecao;
- animacao nunca e a unica evidencia de estado.

### 2.4 Sessao persistente versus aba

- aba e apenas uma view de uma sessao;
- fechar aba nao encerra o bot;
- workspace agrupa projetos;
- tab agrupa sessoes abertas;
- reabrir ultima sessao e fixar sessoes frequentes.

### 2.5 Composer ancorado

- `Enter` envia;
- `Shift+Enter` quebra linha;
- se o bot estiver trabalhando, mostrar seletor explicito **Send / Steer / Queue**;
- nao mudar silenciosamente o significado de `Enter`;
- permissao assume foco inline e bloqueia o composer ate a decisao;
- acoes: **Allow once / Always / Reject**.

### 2.6 Registry unica de comandos

- palette, `/comandos`, menus de contexto e atalhos chamam os mesmos comandos;
- agrupar por categoria;
- destacar sugestoes;
- exibir atalhos;
- busca fuzzy;
- usar prefixo quando houver terminal embutido para nao roubar teclas.

### 2.7 Paridade mouse e teclado

- clique seleciona;
- `Enter` abre detalhes;
- botao direito abre contexto;
- roda rola apenas a regiao sob o cursor;
- scrollbar aceita clique e arraste;
- selecao de texto copia sem acionar a linha;
- toda acao de mouse tem equivalente por teclado.

### 2.8 Contrato de scroll

- timeline acompanha o fim enquanto o usuario nao rolar para cima;
- ao rolar, mostrar `↓ N novas`;
- `End` retoma acompanhamento;
- sidebar, detalhes e timeline tem scroll independente;
- atualizacoes nao deslocam selecao nem movem linhas sob o cursor.

### 2.9 Feedback nao bloqueante

- notificar somente eventos em background;
- atraso curto de ~300–1000 ms evita flashes;
- toast clicavel leva ao bot;
- sprite de ovelha de largura fixa;
- evitar varios emojis ou ASCII grande em todas as linhas;
- animar no maximo working ou selecao;
- permitir desligar movimento.

### 2.10 Detalhes progressivos

- sidebar: identidade, estado e localizacao;
- inspector: modelo, tarefa atual, ultima atividade, custos, erros e acoes;
- `Esc` volta preservando posicao e scroll;
- erros oferecem **Details / Copy / Retry**.

## 3. Tensao de design: ovelha 8x3 versus lista compacta

O usuario forneceu uma face de **8 colunas por 3 linhas**, com acessorios. O padrao observado em OpenCode/Herdr favorece linhas compactas de uma ou duas camadas.

Opcoes a estudar:

1. **Sprite mini na sidebar:** representacao de 1–2 celulas, com nome e estado textual.
2. **Face completa em cartoes/detalhe:** usar a arte 8x3 e os acessorios.
3. **Face compacta de duas linhas:** derivacao da face original, preservando olhos e contorno.
4. **Expansao sob selecao:** linha mini na sidebar; face completa no inspector.

Recomendacao inicial: **mini sprite na sidebar e face 8x3 no detalhe/cartao**. A decisao final depende de teste de legibilidade em 80 colunas.

## 4. Implicacoes para a direcao atual

- A TUI do Sheeps deve ter sidebar esquerda, conteudo central e inspector opcional.
- Workspace/Pasto e Sessao/Tab sao niveis reais, nao apenas filtros.
- O composer deve expor Send/Steer/Queue.
- A palette deve ser a fonte unica de comandos.
- Mouse inclui clique, duplo clique, arraste de divisor, menu de contexto e scroll regional.
- Estados done/unknown precisam de semantica propria, independente do `idle` do Core.
- A ovelha e identidade; o badge textual e estado.

## 5. Fontes

Todas acessadas em **24/11/2026**.

### OpenCode

- [O1] [TUI e fluxos de input](https://opencode.ai/docs/tui/)
- [O2] [Keybinds, tabs, scroll e which-key](https://opencode.ai/docs/keybinds/)
- [O3] [Configuracao de sidebar, tabs, mouse e scroll](https://opencode.ai/docs/cli/config/)
- [O4] [Pagina oficial Terminal](https://opencode.ai/terminal)
- [O5] Repositorio publico: [layout](https://github.com/anomalyco/opencode/blob/dev/packages/tui/src/ui/layout.ts), [sidebar](https://github.com/anomalyco/opencode/blob/dev/packages/tui/src/routes/session/sidebar.tsx), [tabs](https://github.com/anomalyco/opencode/blob/dev/packages/tui/src/component/session-tabs.tsx), [palette](https://github.com/anomalyco/opencode/blob/dev/packages/tui/src/component/command-palette.tsx)
- [O6] [Changelog v2.4.0](https://opencode.ai/changelog/v2.4.0)
- [O7] [Stills oficiais](https://opencode.ai/press)

### Herdr TUI

- [H1] [Quick start e mouse](https://herdr.dev/tui/docs/quick-start/)
- [H2] [Conceitos e estados](https://herdr.dev/tui/docs/concepts/)
- [H3] [Teclado, Goto picker e copy mode](https://herdr.dev/tui/docs/keyboard/)
- [H4] [Agentes](https://herdr.dev/tui/docs/agents/) e [configuracao](https://herdr.dev/tui/docs/configuration/)
- [H5] [Release v0.9.5](https://github.com/herdrdev/herdr/releases/tag/v0.9.5)
- [H6] Repositorio publico: [sidebar](https://github.com/herdrdev/herdr/blob/master/src/ui/sidebar.rs) e [agregacao de estado](https://github.com/herdrdev/herdr/blob/master/src/workspace/aggregate.rs)
- [V1] [Demonstracao visual oficial](https://herdr.dev/tui/)
