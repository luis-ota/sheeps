# Desempenho da TUI do Sheeps

**Status:** medido e dentro das metas (p99).  
**Data da medicao:** 25/11/2026.  
**Commit medido:** `797f540` (`perf(tui): remover subprocesso do startup e enxugar caminho quente`).  
**Comando:** `sheeps bench --samples 1200`.

Este documento registra as metas de latencia da TUI, o resultado do benchmark e as
condicoes em que ele foi obtido. Os numeros sao de um backend de teste deterministico,
nao de um terminal real — leia a secao de limitacoes antes de citar os valores.

## 1. Metas

| Metrica | Meta (p99) | Racional |
|---|---|---|
| `render/frame` | <= 16 ms | Um frame cabe no orcamento de 60 fps, com folga para o compositor do terminal |
| `input-to-render` | <= 50 ms | Tecla processada e desenhada antes do limite de percepcao de resposta |
| `startup/1o frame` | <= 150 ms | Abertura da TUI percebida como imediata |

As metas vivem em `crates/sheeps/src/tui/bench.rs` (`FRAME_P99_TARGET_MS`,
`INPUT_P99_TARGET_MS`, `STARTUP_P99_TARGET_MS`). O benchmark imprime `ok` ou `ACIMA`
por linha e termina com o veredito agregado.

## 2. Resultado — 1200 amostras por metrica e por tamanho

Fixture sintetico com 12 bots. Tempos em milissegundos.

| Tamanho | Metrica | p50 | p95 | p99 | max | Meta p99 | Veredito |
|---|---|---|---|---|---|---|---|
| 80x24 | `render/frame` | 0.075 | 0.079 | 0.082 | 0.118 | <= 16 | ok |
| 80x24 | `input-to-render` | 0.079 | 0.083 | 0.087 | 0.114 | <= 50 | ok |
| 80x24 | `startup/1o frame` | 0.140 | 0.145 | 0.149 | 0.172 | <= 150 | ok |
| 120x40 | `render/frame` | 0.123 | 0.128 | 0.131 | 0.156 | <= 16 | ok |
| 120x40 | `input-to-render` | 0.128 | 0.133 | 0.136 | 0.165 | <= 50 | ok |
| 120x40 | `startup/1o frame` | 0.295 | 0.321 | 0.334 | 0.379 | <= 150 | ok |
| 200x60 | `render/frame` | 0.214 | 0.222 | 0.229 | 0.238 | <= 16 | ok |
| 200x60 | `input-to-render` | 0.219 | 0.226 | 0.232 | 0.273 | <= 50 | ok |
| 200x60 | `startup/1o frame` | 0.675 | 0.718 | 0.787 | 1.066 | <= 150 | ok |

**Resultado:** todas as metas de p99 atendidas, nos tres tamanhos.

Leitura rapida:

- O pior p99 absoluto e `startup/1o frame` em 200x60: **0.787 ms**, cerca de 190x
  abaixo da meta de 150 ms.
- O custo cresce de forma aproximadamente linear com a area: 80x24 -> 200x60
  multiplica a area por ~6.25 e o p99 de render por ~2.8.
- A dispersao e baixa: `max` fica a poucos decimos acima do p99 em todas as linhas.

## 3. O que cada metrica mede

Tudo roda contra o `TestBackend` do Ratatui, sem TTY, sem PTY e sem syscalls de I/O.

| Metrica | Trecho cronometrado |
|---|---|
| `render/frame` | `Terminal::draw` + `ui::draw` completo, apos 25 frames de aquecimento |
| `input-to-render` | `App::handle_event` + `Terminal::draw`; alterna `Down`/`Up` para exercitar a navegacao |
| `startup/1o frame` | `App::new` (com resolucao de hora local e montagem do snapshot) + `Terminal::new` + primeiro `draw` |

Percentis calculados por **nearest-rank** sobre as amostras ordenadas; `max` e a
ultima amostra. O runtime e um fixture sintetico (`BenchRuntime`) exclusivo do
subcomando: ele gera snapshot e tela sem tocar em `sheeps-herdr`.

## 4. Ambiente

| Item | Valor |
|---|---|
| Maquina | instabox (VM Linux x86_64), caixa efemera de CI |
| Sistema | Linux x86_64 |
| Toolchain | Rust stable 1.100.0 |
| Build | perfil `release` (`target/release/sheeps`) |
| Data/hora | 2026-11-25T03:33:09-03:00 |
| Backend | `ratatui::backend::TestBackend` (deterministico) |
| Fixture | 12 bots sinteticos |
| Cor | `ColorLevel::NoColor` |
| Animacoes | desligadas (`animation: false`) |

Como reproduzir:

```sh
# dentro do workspace, binario otimizado
just run-release bench --samples 1200

# ou, com o binario ja instalado/compilado
sheeps bench --samples 1200
```

Opcoes relevantes: `--samples <n>` (padrao 1000, limitado a 2..=100000),
`--bots <n>` (padrao 12, limitado a 1..=500) e `--plain` (modo textual, sem
ornamentos Unicode).

Use sempre o perfil `release`: o perfil debug custa cerca de 10x por frame e
distorce a medicao (ver comentario em `justfile`).

## 5. Limitacoes

Estes numeros provam que o desenho da TUI e barato, nao que o terminal real seja
instantaneo. Fora do escopo medido:

- **I/O do terminal.** Escrever o buffer no PTY, fazer flush e esperar o emulador
  renderizar nao esta no cronometro. Em terminais reais esse costuma ser o maior
  componente do frame.
- **Cores.** O bench roda com `NoColor`; um tema colorido emite mais bytes por
  celula.
- **Animacoes.** Desligadas no fixture. A TUI interativa anima e redesenha com
  mais frequencia.
- **Runtime real.** Latencia de `sheeps-herdr`, leitura de eventos e atualizacao
  de snapshot com dados reais nao sao exercitadas.
- **Eventos do sistema.** Resize, mouse e rajadas de teclas reais nao entram na
  amostragem.

Para medir o caminho completo, o proximo passo e um teste com PTY real (ou
`vt100` aplicando a saida) comparando o mesmo conjunto de metas.

## 6. Historico

| Data | Commit | Amostras | Resultado |
|---|---|---|---|
| 25/11/2026 | `797f540` | 1200 | todas as metas p99 atendidas; pior p99 0.787 ms (startup em 200x60) |

Atualize esta tabela quando as metas, o fixture ou o ambiente mudarem de forma
relevante, e registre no mesmo commit o motivo da mudanca.
