# TUI Sheeps

A TUI principal do Sheeps usa Ratatui/Crossterm e mantém o CLI de cada ovelha
em um parser VT real (`vt100`), não em um transcript linha a linha.

```sh
cargo run -p sheeps -- tui
cargo run -p sheeps -- tui --plain
NO_COLOR=1 cargo run -p sheeps -- tui
```

Nesta fase o adapter do `herdr-core` ainda não está ligado: a TUI abre em
estado vazio e mostra o motivo, sem inventar bots, terminais ou aprovações.
`RuntimePort` é a porta para plugar o adaptador real: snapshot, binding
canônico do terminal, eventos de bytes/status, input, resize e decisões de
aprovação. A UI não conhece JSON-RPC nem SQLite.

## Navegação

- `↑/↓` ou `j/k`: selecionar na sidebar.
- `Enter` ou duplo clique: abrir e anexar ao CLI.
- `a`: anexar; `Ctrl+B t`: observar; `Ctrl+B Esc`: desanexar.
- `/`: buscar; `Ctrl+K`: paleta; `Ctrl+B g`: ir para; `?`: ajuda.
- Arraste o divisor da sidebar para redimensioná-la; `Ctrl+B ]` alarga,
  `Ctrl+B [` estreita e `Ctrl+B \` restaura a largura padrão.
- Em modo anexado, `Esc`, `q` e as demais teclas vão ao CLI. Use o prefixo
  `Ctrl+B` para comandos da TUI.
- A roda do mouse rola apenas o painel sob o cursor. Clique, duplo clique e
  drag são normalizados antes de chegar ao reducer.

## Benchmark de latência

```sh
cargo run -p sheeps --release -- bench                       # 1000 amostras, 12 bots
cargo run -p sheeps --release -- bench --samples 2000 --bots 24 --plain
```

Para cada tamanho (80x24, 120x40, 200x60), com backend sintético determinístico
(sem TTY), o bench reporta p50/p95/p99/máximo de:

- `render/frame` — custo de desenhar um frame completo;
- `input-to-render` — tecla processada e frame redesenhado;
- `startup/1o frame` — `App::new` + primeiro draw, incluindo a resolução da
  hora local.

Metas de p99: frame <= 16 ms · input-to-render <= 50 ms · startup <= 150 ms.
O runtime do bench é um fixture sintético exclusivo do subcomando; a TUI
interativa não o usa.

## Cores e acessibilidade

A paleta segue `docs/product/tui-direction.md`. O nível de cor é explícito:
truecolor, 256, 16 ou nenhuma. `NO_COLOR` e `--plain` desligam RGB, animação e
ornamentos Unicode; badges textuais, contornos e o sprite ASCII continuam
presentes. `SHEEPS_COLOR=truecolor|256|16|none` força um nível.

Todo texto da moldura da TUI é minúsculo — nomes, pastos, canais, botões,
títulos, ajuda e mensagens. A saída do CLI embutido não é alterada, porque é
conteúdo de outro processo. O capataz decorativo do estado vazio chama-se
`bento`.

## Movimento

O movimento é opcional e limitado a um punhado de quadros:

- pulinho curto ao selecionar uma ovelha;
- balanço discreto enquanto ela trabalha ou prepara o ambiente;
- piscada ocasional parada ou pronta;
- atenção sem piscar quando ela precisa de você;
- brilho curto quando o estado vira pronto para revisão;
- mascote `bento` balançando e piscando no estado vazio.

`SHEEPS_NO_ANIMATION=1`, `SHEEPS_REDUCE_MOTION=1` ou `--plain` desligam tudo.
A animação pausa quando a janela perde foco, não redesenha sem mudança de
quadro, não anima falha/desconhecido e não toca no terminal VT.
