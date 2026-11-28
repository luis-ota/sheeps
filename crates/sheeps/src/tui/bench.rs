//! Benchmark de latência da TUI.
//!
//! Mede render/frame, input-to-render e startup com o `TestBackend` do
//! Ratatui (determinístico, sem TTY). O runtime aqui é um fixture sintético
//! exclusivo deste subcomando — a TUI interativa não usa nada deste módulo.

use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{Terminal, backend::TestBackend};

use super::app::{App, TuiOptions};
use super::input::InputEvent;
use super::runtime::{Approval, RuntimeEvent, RuntimePort, TerminalBinding};
use super::state::{
    Accessory, BotId, BotStatus, BotView, ConnectionState, RunId, Snapshot, ThreadKind, ThreadView,
    WorkspaceView,
};
use super::theme::ColorLevel;
use super::ui;
use sheeps_core::ports::{IdGenerator, UlidIdGenerator};

/// Metas de p99 acordadas (ms).
const FRAME_P99_TARGET_MS: f64 = 16.0;
const INPUT_P99_TARGET_MS: f64 = 50.0;
const STARTUP_P99_TARGET_MS: f64 = 150.0;

const SIZES: [(u16, u16); 3] = [(80, 24), (120, 40), (200, 60)];

/// Run ID sintético criado pela porta canônica de identidades.
fn next_run_id() -> RunId {
    let mut ids = UlidIdGenerator;
    ids.run_id().expect("gerador de ULID")
}

#[derive(Debug, Clone)]
pub struct BenchConfig {
    pub samples: u32,
    pub bots: u32,
    pub plain: bool,
}

pub fn run(config: BenchConfig) -> Result<(), String> {
    let config = BenchConfig {
        samples: config.samples.clamp(2, 100_000),
        bots: config.bots.clamp(1, 500),
        plain: config.plain,
    };
    println!(
        "sheeps bench — TestBackend sintético · {} amostras/métrica · {} bots no fixture",
        config.samples, config.bots
    );
    println!(
        "metas p99: frame <= {FRAME_P99_TARGET_MS:.0} ms · input-to-render <= \
         {INPUT_P99_TARGET_MS:.0} ms · startup <= {STARTUP_P99_TARGET_MS:.0} ms"
    );

    let mut acima = 0usize;
    for (width, height) in SIZES {
        let frame = bench_frame(width, height, &config)?;
        let input = bench_input_to_render(width, height, &config)?;
        let startup = bench_startup(width, height, &config)?;
        let canvas = bench_canvas(width, height, &config)?;
        for (metric, stats, target) in [
            ("render/frame", frame, FRAME_P99_TARGET_MS),
            ("input-to-render", input, INPUT_P99_TARGET_MS),
            ("startup/1o frame", startup, STARTUP_P99_TARGET_MS),
            ("canvas/frame", canvas, FRAME_P99_TARGET_MS),
        ] {
            let ok = stats.p99 <= target;
            if !ok {
                acima += 1;
            }
            println!(
                "{:>4}x{:<4} {:<17} p50 {:>9.3}  p95 {:>9.3}  p99 {:>9.3}  max {:>9.3} ms  \
                 meta p99 <= {:.0}  {}",
                width,
                height,
                metric,
                stats.p50,
                stats.p95,
                stats.p99,
                stats.max,
                target,
                if ok { "ok" } else { "ACIMA" }
            );
        }
    }
    if acima == 0 {
        println!("resultado: todas as metas de p99 atendidas");
    } else {
        println!("resultado: {acima} métrica(s) acima da meta de p99");
    }
    Ok(())
}

#[derive(Debug, Clone, Copy)]
pub struct Stats {
    pub p50: f64,
    pub p95: f64,
    pub p99: f64,
    pub max: f64,
}

/// Percentis pelo método nearest-rank; entrada em `Duration`, saída em ms.
pub fn stats(mut samples: Vec<Duration>) -> Stats {
    samples.sort();
    let n = samples.len();
    let pick = |q: f64| {
        let index = (q * n as f64).ceil() as usize;
        let index = index.clamp(1, n) - 1;
        samples[index].as_secs_f64() * 1000.0
    };
    Stats {
        p50: pick(0.50),
        p95: pick(0.95),
        p99: pick(0.99),
        max: samples[n - 1].as_secs_f64() * 1000.0,
    }
}

fn make_options(config: &BenchConfig) -> TuiOptions {
    TuiOptions {
        plain: config.plain,
        unicode: !config.plain,
        animation: false,
        // `None` força `App::new` a resolver a hora local — parte real do startup.
        hour: None,
        color_level: ColorLevel::NoColor,
    }
}

fn setup(
    width: u16,
    height: u16,
    config: &BenchConfig,
) -> Result<(Terminal<TestBackend>, App), String> {
    let mut app = App::new(
        Box::new(BenchRuntime::new(config.bots)),
        make_options(config),
    );
    app.select_first();
    let terminal = Terminal::new(TestBackend::new(width, height))
        .map_err(|error| format!("backend de teste: {error}"))?;
    Ok((terminal, app))
}

fn bench_frame(width: u16, height: u16, config: &BenchConfig) -> Result<Stats, String> {
    let (mut terminal, mut app) = setup(width, height, config)?;
    time_draws(&mut terminal, &mut app, config)
}

/// Same fixture as `bench_frame`, with the canvas overlay open.
fn bench_canvas(width: u16, height: u16, config: &BenchConfig) -> Result<Stats, String> {
    let (mut terminal, mut app) = setup(width, height, config)?;
    app.show_canvas();
    time_draws(&mut terminal, &mut app, config)
}

fn time_draws(
    terminal: &mut Terminal<TestBackend>,
    app: &mut App,
    config: &BenchConfig,
) -> Result<Stats, String> {
    for _ in 0..25 {
        terminal
            .draw(|frame| {
                let _ = ui::draw(app, frame);
            })
            .map_err(|error| format!("draw: {error}"))?;
    }
    let mut samples = Vec::with_capacity(config.samples as usize);
    for _ in 0..config.samples {
        let start = Instant::now();
        terminal
            .draw(|frame| {
                let _ = ui::draw(app, frame);
            })
            .map_err(|error| format!("draw: {error}"))?;
        samples.push(start.elapsed());
    }
    Ok(stats(samples))
}

fn bench_input_to_render(width: u16, height: u16, config: &BenchConfig) -> Result<Stats, String> {
    let (mut terminal, mut app) = setup(width, height, config)?;
    // Warmup: sessão/terminal já vinculados pelo setup.
    terminal
        .draw(|frame| {
            let _ = ui::draw(&mut app, frame);
        })
        .map_err(|error| format!("draw: {error}"))?;
    let down = KeyEvent::new(KeyCode::Down, KeyModifiers::NONE);
    let up = KeyEvent::new(KeyCode::Up, KeyModifiers::NONE);
    let mut samples = Vec::with_capacity(config.samples as usize);
    for index in 0..config.samples {
        let event = if index % 2 == 0 { down } else { up };
        let start = Instant::now();
        app.handle_event(InputEvent::Key(event), Instant::now());
        terminal
            .draw(|frame| {
                let _ = ui::draw(&mut app, frame);
            })
            .map_err(|error| format!("draw: {error}"))?;
        samples.push(start.elapsed());
    }
    Ok(stats(samples))
}

fn bench_startup(width: u16, height: u16, config: &BenchConfig) -> Result<Stats, String> {
    let mut samples = Vec::with_capacity(config.samples as usize);
    for _ in 0..config.samples {
        let start = Instant::now();
        let (mut terminal, mut app) = setup(width, height, config)?;
        terminal
            .draw(|frame| {
                let _ = ui::draw(&mut app, frame);
            })
            .map_err(|error| format!("draw: {error}"))?;
        samples.push(start.elapsed());
        drop(terminal);
        drop(app);
    }
    Ok(stats(samples))
}

/// Runtime sintético do benchmark. Nenhum dado daqui aparece na TUI real.
pub struct BenchRuntime {
    bots: usize,
}

impl BenchRuntime {
    pub fn new(bots: u32) -> Self {
        Self {
            bots: bots.clamp(1, 500) as usize,
        }
    }
}

impl RuntimePort for BenchRuntime {
    fn snapshot(&mut self) -> Result<Snapshot, String> {
        Ok(synthetic_snapshot(self.bots))
    }

    fn bind_terminal(&mut self, bot_id: BotId) -> Result<Option<TerminalBinding>, String> {
        Ok(Some(TerminalBinding {
            terminal_id: format!("bench-{bot_id}"),
            run_id: next_run_id(),
            attempt: 1,
            provider: "bench".into(),
            workspace: "bench".into(),
        }))
    }

    fn terminal_snapshot(&mut self, _bot_id: BotId) -> Result<Vec<u8>, String> {
        Ok(synthetic_screen(self.bots))
    }

    fn subscribe(&mut self) -> Result<Receiver<RuntimeEvent>, String> {
        Err("bench não consome canal de eventos".into())
    }

    fn send_input(&mut self, _bot_id: BotId, _bytes: Vec<u8>) -> Result<(), String> {
        Ok(())
    }

    fn send_mouse(&mut self, _bot_id: BotId, _bytes: Vec<u8>) -> Result<(), String> {
        Ok(())
    }

    fn resize(&mut self, _bot_id: BotId, _rows: u16, _cols: u16) -> Result<(), String> {
        Ok(())
    }

    fn approve(&mut self, _bot_id: BotId, _approval_id: &str) -> Result<(), String> {
        Ok(())
    }

    fn reject(&mut self, _bot_id: BotId, _approval_id: &str) -> Result<(), String> {
        Ok(())
    }
}

fn synthetic_snapshot(bots: usize) -> Snapshot {
    let total = bots.max(1);
    let ids: Vec<BotId> = (0..total)
        .map(|index| {
            BotId::parse(&format!("01K46BENCH{index:016X}")).expect("id sintético do bench")
        })
        .collect();
    let statuses = [
        BotStatus::Working,
        BotStatus::Blocked,
        BotStatus::Done,
        BotStatus::Idle,
        BotStatus::Preparing,
        BotStatus::Unknown,
    ];
    let bots_view: Vec<BotView> = ids
        .iter()
        .enumerate()
        .map(|(index, id)| {
            let status = statuses[index % statuses.len()];
            BotView {
                id: *id,
                name: format!("bot-{index:02}"),
                provider: "bench".into(),
                workspace: "bench".into(),
                status,
                task: format!("tarefa sintética {index:02}"),
                elapsed: Duration::from_secs(60 * index as u64 + 13),
                accessory: Accessory::None,
                unread: matches!(status, BotStatus::Blocked | BotStatus::Done),
                seen: false,
                run_id: Some(next_run_id()),
                cost_usd: 0.01 * (index % 90) as f64,
                acceptance_criteria: vec!["critério sintético do bench".into()],
                approval: (status == BotStatus::Blocked).then(|| Approval {
                    id: format!("apr-bench-{index}"),
                    action: "synthetic benchmark action".into(),
                    destination: "bench".into(),
                    payload: "{\"bench\":true}".into(),
                    expires_in: Duration::from_secs(60),
                }),
            }
        })
        .collect();

    let private_count = if total >= 6 { 2 } else { 0 };
    let channel_ids: Vec<BotId> = ids[..total - private_count].to_vec();
    let mid = channel_ids.len().div_ceil(2);
    let threads = vec![
        ThreadView {
            workspace: "bench-a".into(),
            id: "canal-a".into(),
            name: "canal-a".into(),
            kind: ThreadKind::Channel,
            expanded: true,
            bot_ids: channel_ids[..mid].to_vec(),
            unread: 0,
        },
        ThreadView {
            workspace: "bench-a".into(),
            id: "canal-b".into(),
            name: "canal-b".into(),
            kind: ThreadKind::Channel,
            expanded: true,
            bot_ids: channel_ids[mid..].to_vec(),
            unread: 0,
        },
    ];
    Snapshot {
        workspaces: vec![
            WorkspaceView {
                workspace: "bench-a".into(),
                name: "bench-a".into(),
                path: "~/bench/a".into(),
                expanded: true,
                threads: threads.clone(),
                bot_ids: ids.clone(),
            },
            WorkspaceView {
                workspace: "bench-b".into(),
                name: "bench-b".into(),
                path: "~/bench/b".into(),
                expanded: false,
                threads: Vec::new(),
                bot_ids: Vec::new(),
            },
        ],
        bots: bots_view,
        connection: ConnectionState::Connected,
    }
}

fn synthetic_screen(bots: usize) -> Vec<u8> {
    let lines = bots.max(1) * 2 + 8;
    let mut out = String::from("\x1b[?1049h\x1b[2J\x1b[H");
    for index in 0..lines {
        let color = 31 + (index % 6) as u8;
        out.push_str(&format!(
            "\x1b[{color}mlinha {index:03}\x1b[0m \x1b[1mdados do run\x1b[0m\x1b[0m\r\n"
        ));
    }
    out.push_str("\x1b[36m>\x1b[0m ");
    out.into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percentis_usam_ordem_e_limites() {
        let samples: Vec<Duration> = (1..=100u32)
            .map(|value| Duration::from_millis(u64::from(value)))
            .collect();
        let stats = stats(samples);
        assert_eq!(stats.p50, 50.0);
        assert_eq!(stats.p95, 95.0);
        assert_eq!(stats.p99, 99.0);
        assert_eq!(stats.max, 100.0);
    }

    #[test]
    fn bench_rodada_curta_sem_panico() {
        let config = BenchConfig {
            samples: 4,
            bots: 2,
            plain: true,
        };
        run(config).expect("bench curto deve passar");
    }
}
