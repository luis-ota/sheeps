# Estudo tecnico de interacao da TUI

**Data:** 24/11/2026  
**Escopo:** viabilidade e padroes para uma TUI Rust totalmente interativa com mouse e teclado. Nenhum codigo de projeto foi criado.

## 1. Conclusao

A combinacao recomendada para o estudo e **Ratatui 0.30.2 + Crossterm 0.29.0**. Ela suporta:

- captura de mouse, teclado, scroll, drag e resize;
- cores por celula, inclusive truecolor;
- layout responsivo;
- hit-testing definido pela aplicacao;
- restaurar raw mode e alternate screen;
- implementacao propria de clique simples, duplo clique e hover.

O ponto principal e que **Ratatui nao roteia eventos automaticamente para widgets**. O Sheeps precisa manter um mapa de areas clicaveis, recalcula-lo a cada frame e normalizar gestos antes de despachar acoes de dominio.

A cota do Context7 estava indisponivel no momento da consulta de conteudo. A validacao foi feita nas documentacoes oficiais do docs.rs e no fonte oficial das versoes.

## 2. Dependencias recomendadas para estudo

```toml
[dependencies]
ratatui = { version = "=0.30.2", default-features = false, features = ["crossterm"] }
crossterm = { version = "=0.29.0", default-features = false, features = ["events"] }
```

Fixar versoes exatas e justificavel porque:

- a API do Core do Herdr tambem e preview;
- o comportamento de mouse varia entre versoes e plataformas;
- upgrades devem passar por testes de contrato e smoke nativo.

## 3. Ciclo de vida do terminal

### Fatos verificados

- `ratatui::init()` retorna `DefaultTerminal`, nao `Result`.
- `ratatui::try_init()` retorna `io::Result`.
- `ratatui::run()` inicializa, executa o closure e restaura o terminal no retorno normal ou em `Err`.
- `init()`, `run()` e `restore()` **nao habilitam nem desabilitam captura de mouse**.
- `Terminal::drop()` nao restaura raw mode nem alternate screen; apenas tenta mostrar o cursor.
- `std::process::exit()` pode impedir `Drop` e a restauracao.

### Padrao recomendado

Usar `ratatui::run()` e um guard RAII para mouse:

```rust
struct MouseCaptureGuard;

impl MouseCaptureGuard {
    fn enable() -> std::io::Result<Self> {
        crossterm::execute!(std::io::stdout(), crossterm::event::EnableMouseCapture)?;
        Ok(Self)
    }
}

impl Drop for MouseCaptureGuard {
    fn drop(&mut self) {
        let _ = crossterm::execute!(
            std::io::stdout(),
            crossterm::event::DisableMouseCapture
        );
    }
}
```

O guard e destruido antes de `ratatui::run()` restaurar o terminal. Em panic, o hook do Ratatui restaura raw mode/alternate screen e o `Drop` desativa o mouse durante o unwinding.

### Implicacao para o Sheeps

- captura de mouse deve ser uma preocupacao da camada de experiencia;
- o dominio nao deve conhecer detalhes de terminal;
- testes devem verificar disable/restore em saida normal, erro e panic;
- oferecer atalho para alternar mouse e permitir operacao somente por teclado.

## 4. Modelo de eventos

### Mouse

```rust
pub struct MouseEvent {
    pub kind: MouseEventKind,
    pub column: u16,
    pub row: u16,
    pub modifiers: KeyModifiers,
}

pub enum MouseEventKind {
    Down(MouseButton),
    Up(MouseButton),
    Drag(MouseButton),
    Moved,
    ScrollDown,
    ScrollUp,
    ScrollLeft,
    ScrollRight,
}
```

Fatos importantes:

- `column` e `row` ja sao zero-based; nao subtrair `1`;
- `Moved` e movimento sem botao; `Drag` e movimento com botao pressionado;
- cada evento de scroll representa um passo, sem delta numerico;
- `EnableMouseCapture` ativa os modos `1000`, `1002`, `1003`, `1015` e `1006`;
- alguns terminais nao identificam corretamente o botao em `Up`/`Drag`;
- modificadores podem variar por plataforma.

### Teclado

- filtrar `KeyEventKind::Press` para nao executar acoes duas vezes;
- manter equivalentes de teclado para toda acao de mouse;
- nao depender de keyboard enhancement flags para o comportamento basico.

### Resize e foco

- `Event::Resize(cols, rows)` e um sinal para redesenhar, nao a fonte definitiva do layout;
- usar `frame.area()` como raiz;
- invalidar clicks pendentes, drags e hit areas ao redimensionar ou perder foco;
- `Frame::size()` esta deprecated; usar `frame.area()`.

## 5. Hit-testing

Ratatui nao faz roteamento automatico. A aplicacao mantem uma lista de areas:

```text
HitArea {
    rect: Rect,
    action: UiAction,
    layer: usize,
}
```

Regras:

- recalcular todas as areas durante cada draw bem-sucedido;
- publicar a geometria somente depois do draw;
- procurar hits na ordem reversa, para overlays ficarem acima;
- `Rect::contains()` usa limites half-open:

```text
x <= column < x + width
y <= row    < y + height
```

- para viewport inline/fixed, primeiro testar a area e so depois converter para coordenada local;
- nunca subtrair de `u16` antes do `contains()`, para evitar underflow.

### Camadas sugeridas

1. overlays e command palette;
2. menus de contexto e botoes;
3. tabs e sidebar;
4. cartoes/linhas de ovelhas;
5. terminal e area de scroll;
6. fundo decorativo.

### Separacao recomendada

```text
Evento bruto -> Normalizador de gesto -> Hit-test -> UiAction -> Comando de dominio
```

O dominio recebe algo como `SelectBot`, `OpenDetail`, `ApproveGate` ou `ScrollEvents`, nao coordenadas de mouse.

## 6. Scroll

Manter tres conceitos separados:

1. posicao absoluta do mouse no terminal;
2. posicao local dentro do viewport;
3. indice no conteudo completo.

Regras:

- rolar somente quando o cursor estiver dentro da area de scroll;
- calcular `max_scroll = conteudo.height.saturating_sub(viewport.height)`;
- limitar o offset apos resize e mudanca de conteudo;
- se cada linha visivel ja guarda o indice absoluto, nao somar `scroll` novamente;
- escolher passo por aplicacao, por exemplo 1 ou 3 linhas por evento;
- suportar `PgUp`, `PgDn`, `Ctrl+U` e `Ctrl+D` como equivalentes.

## 7. Clique simples, duplo clique e drag

**Crossterm 0.29 nao possui `MouseEventKind::DoubleClick`.** O parser do Windows tambem trata o flag nativo como press/release comum.

Politica recomendada:

1. `Down(Left)` registra botao, posicao, alvo e timestamp.
2. `Up(Left)` confirma clique simples somente se botao e posicao coincidirem.
3. `Drag` cancela o clique pendente.
4. O segundo `Down` no mesmo alvo dentro de uma janela, por exemplo **400 ms**, vira duplo clique.
5. O clique simples fica pendente ate a janela expirar.
6. Assim, um gesto nunca dispara simples e duplo ao mesmo tempo.
7. Resize, perda de foco ou troca de captura limpam o estado.

O loop principal deve usar `event::poll(timeout)` para esperar ate o deadline do clique pendente. Sem timer, uma interface com `read()` bloqueante nao consegue adiar o clique simples.

### Comparacao de alvo

Alem da celula, comparar um identificador estavel do alvo quando cliques proximos em linhas diferentes nao devem contar como duplo. O alvo deve ser resolvido no `Down` e reconfirmado no `Up`.

## 8. Teclado e mouse em paridade

| Acao | Mouse | Teclado |
|---|---|---|
| Selecionar ovelha | clique | setas, `j`/`k` |
| Abrir detalhe | duplo clique | `Enter` |
| Rolar | roda/trackpad | `PgUp`/`PgDn` |
| Alternar aba | clique | `1`/`2`/`3`, `Tab` |
| Aprovar | botao | `a` |
| Recusar | botao | `d` |
| Buscar | campo | `/` |
| Command palette | botao | `Ctrl+K` ou `:` |
| Ajuda | botao | `?` |
| Fechar overlay | `X` | `Esc` |
| Sair | botao | `q` |

A interface nunca deve exigir mouse para uma acao critica.

## 9. Armadilhas principais

1. `ratatui::restore()` nao desliga mouse.
2. `Terminal::drop()` nao restaura o terminal inteiro.
3. `init()` nao retorna `Result` na 0.30.2.
4. Nao subtrair `1` das coordenadas de mouse.
5. Nao confiar no botao reportado por `Up`/`Drag` em todos os terminais.
6. Modificadores variam entre plataformas.
7. Nao reutilizar hit areas apos resize.
8. Nao usar dimensoes de `Event::Resize` para layout.
9. Nao executar acao no `Down` sem tratar drag.
10. Nao disparar simples e duplo para o mesmo gesto.
11. Nao usar `println!` dentro da alternate screen.
12. Nao usar `std::process::exit()` no caminho normal.

## 10. Testes recomendados

- eventos sinteticos para clique, duplo clique, drag e scroll;
- hit-testing com areas sobrepostas e overlays;
- coordenadas zero-based e limites half-open;
- resize mantendo selecao, foco e offset validos;
- perda de foco cancelando gestos;
- restore em saida normal, erro e panic;
- paridade teclado/mouse para cada acao;
- snapshots de layout em 80x24, 120x32 e 160x40;
- smoke nativo em Linux, macOS e Windows;
- terminals com e sem truecolor;
- `NO_COLOR` e fallback 256/16 cores.

## 11. Implicacoes arquiteturais

- criar um modulo de experiencia separado do dominio;
- representar acoes de UI como enums tipados;
- manter hit areas e gestos como estado efemero de UI;
- recalcular geometria a cada draw;
- usar `poll()` quando houver temporizadores de interacao;
- isolar Captura/Restore em guards RAII;
- testar o normalizador de eventos sem terminal real;
- executar smoke com terminal real em CI ou manualmente por plataforma.

## 12. Fontes oficiais

Consultadas em **24/11/2026**:

- [Ratatui 0.30.2 — init/run/panic hook](https://docs.rs/ratatui/0.30.2/ratatui/init/index.html)
- [Ratatui 0.30.2 — restore](https://docs.rs/ratatui/0.30.2/ratatui/fn.restore.html)
- [Frame::area](https://docs.rs/ratatui/0.30.2/ratatui/prelude/struct.Frame.html#method.area)
- [Terminal e viewports](https://docs.rs/ratatui/0.30.2/ratatui/prelude/struct.Terminal.html)
- [Rect::contains](https://docs.rs/ratatui/0.30.2/ratatui/layout/struct.Rect.html#method.contains)
- [Position](https://docs.rs/ratatui/0.30.2/ratatui/layout/struct.Position.html)
- [Crossterm 0.29 — MouseEvent](https://docs.rs/crossterm/0.29.0/crossterm/event/struct.MouseEvent.html)
- [MouseEventKind](https://docs.rs/crossterm/0.29.0/crossterm/event/enum.MouseEventKind.html)
- [Event](https://docs.rs/crossterm/0.29.0/crossterm/event/enum.Event.html)
- [EnableMouseCapture](https://docs.rs/crossterm/0.29.0/crossterm/event/struct.EnableMouseCapture.html)
- [DisableMouseCapture](https://docs.rs/crossterm/0.29.0/crossterm/event/struct.DisableMouseCapture.html)
- [KeyModifiers](https://docs.rs/crossterm/0.29.0/crossterm/event/struct.KeyModifiers.html)
- [poll](https://docs.rs/crossterm/0.29.0/crossterm/event/fn.poll.html) e [read](https://docs.rs/crossterm/0.29.0/crossterm/event/fn.read.html)
- [Parser Unix](https://github.com/crossterm-rs/crossterm/blob/0.29/src/event/sys/unix/parse.rs)
- [Parser Windows](https://github.com/crossterm-rs/crossterm/blob/0.29/src/event/sys/windows/parse.rs)
