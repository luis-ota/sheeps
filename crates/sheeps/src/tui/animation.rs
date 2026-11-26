//! Relógio de animação da TUI.
//!
//! O objetivo é movimento discreto com custo previsível: nenhum frame é
//! desenhado sem que o desenho mude, o foco perdido pausa tudo e estados
//! críticos (falha/desconhecido) ficam parados. As durações são generosas de
//! propósito — a TUI não é um jogo e não deve competir com o terminal embutido.

use std::time::{Duration, Instant};

use super::state::BotStatus;

/// Stable, evenly distributed wool points used by the cinematic entry screen.
pub(crate) fn flock_points(count: usize) -> Vec<[f32; 3]> {
    (0..count)
        .map(|i| {
            let y = 1.0 - 2.0 * (i as f32 + 0.5) / count.max(1) as f32;
            let radius = (1.0 - y * y).sqrt();
            let angle = i as f32 * 2.399_963_1;
            [radius * angle.cos(), y, radius * angle.sin()]
        })
        .collect()
}

pub(crate) fn project(
    point: [f32; 3],
    angle: f32,
    width: f32,
    height: f32,
) -> Option<(f32, f32, f32)> {
    let (sin, cos) = angle.sin_cos();
    let x = point[0] * cos - point[2] * sin;
    let z = point[0] * sin + point[2] * cos;
    let depth = 3.0 / (3.0 + z);
    let out = (
        width * 0.5 + x * depth * width * 0.34,
        height * 0.5 - point[1] * depth * height * 0.42,
        z,
    );
    out.0.is_finite().then_some(out)
}

pub(crate) fn intro_position(seconds: f32, index: usize, left: f32, right: f32) -> f32 {
    let lane = index as f32 - 1.0;
    let target = (left + right) * 0.5 + lane * 10.0 - 4.0;
    let from = if index % 2 == 0 {
        left - 12.0
    } else {
        right + 2.0
    };
    let p = (seconds / 1.55).clamp(0.0, 1.0);
    let eased = p * p * (3.0 - 2.0 * p);
    from + (target - from) * eased
}

pub(crate) fn intro_pose(seconds: f32, index: usize) -> Pose {
    Pose {
        hop: u8::from(
            (seconds < 2.0 && (seconds * 7.0 + index as f32).sin() > 0.0)
                || (index == 1 && (2.15..2.65).contains(&seconds)),
        ),
        blink: index == 1 && (2.45..2.85).contains(&seconds),
        fx: if index == 1 {
            Fx::Sparkle((seconds * 4.0) as u8)
        } else {
            Fx::Working((seconds * 4.0 + index as f32) as u8)
        },
    }
}

#[cfg(test)]
mod intro_geometry_tests {
    use super::*;
    #[test]
    fn point_cloud_is_deterministic_and_projection_finite() {
        let a = flock_points(600);
        assert_eq!(a, flock_points(600));
        assert_eq!(a.len(), 600);
        assert!(
            a.iter()
                .all(|p| project(*p, 1.25, 80.0, 24.0).unwrap().0.is_finite())
        );
    }

    #[test]
    fn intro_positions_and_poses_are_deterministic() {
        let a = intro_position(1.1, 2, 0.0, 80.0);
        assert_eq!(a, intro_position(1.1, 2, 0.0, 80.0));
        let pose = intro_pose(2.5, 1);
        assert_eq!(pose, intro_pose(2.5, 1));
        assert!(pose.hop == 1 && pose.blink);
        assert!(intro_position(0.0, 0, 0.0, 80.0) < 0.0);
    }
}

const STEP_BURST: Duration = Duration::from_millis(110);
const STEP_WORKING: Duration = Duration::from_millis(240);
const STEP_PREPARING: Duration = Duration::from_millis(360);
const STEP_WAITING: Duration = Duration::from_millis(520);
const STEP_MASCOT: Duration = Duration::from_millis(640);
const STEP_BLINK: Duration = Duration::from_millis(120);
const BLINK_EVERY: Duration = Duration::from_secs(4);

const HOP_STEPS: u8 = 6;
const SPARKLE_STEPS: u8 = 8;

/// Efeito desenhado ao lado da face. O texto do badge continua sendo a
/// indicação autoritativa do estado; isto é só companhia visual.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Fx {
    #[default]
    None,
    Working(u8),
    Alert(u8),
    Sparkle(u8),
}

/// Pose de um quadro. `hop` sobe no máximo uma linha, `blink` fecha os olhos
/// e `fx` escolhe o glifo ao lado da ovelha.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Pose {
    pub hop: u8,
    pub blink: bool,
    pub fx: Fx,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Burst {
    Hop,
    Sparkle,
}

#[derive(Debug, Clone)]
pub struct Animation {
    enabled: bool,
    focused: bool,
    frame: u64,
    last_step: Instant,
    burst: Option<Burst>,
    burst_left: u8,
    blink_left: u8,
    next_blink: Instant,
    context: Option<BotStatus>,
}

impl Animation {
    pub fn new(enabled: bool, now: Instant) -> Self {
        Self {
            enabled,
            focused: true,
            frame: 0,
            last_step: now,
            burst: None,
            burst_left: 0,
            blink_left: 0,
            next_blink: now + BLINK_EVERY,
            context: None,
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    fn active(&self) -> bool {
        self.enabled && self.focused
    }

    /// Muda o estado observado. Entrar em `Done` dispara um brilho curto;
    /// nenhum outro estado ganha animação contínua nova.
    pub fn set_context(&mut self, status: Option<BotStatus>, now: Instant) {
        if self.context == status {
            return;
        }
        self.context = status;
        self.blink_left = 0;
        self.next_blink = now + BLINK_EVERY;
        self.last_step = now;
        if matches!(status, Some(BotStatus::Failed) | Some(BotStatus::Unknown)) {
            self.burst = None;
            self.burst_left = 0;
        }
        if status == Some(BotStatus::Done) {
            self.start_burst(Burst::Sparkle, now);
        }
    }

    /// Pedido explícito de pulinho (seleção, abertura de painel).
    pub fn request_hop(&mut self, now: Instant) {
        self.start_burst(Burst::Hop, now);
    }

    pub fn set_focused(&mut self, focused: bool, now: Instant) {
        if self.focused == focused {
            return;
        }
        self.focused = focused;
        if focused {
            self.last_step = now;
            self.next_blink = now + BLINK_EVERY;
        }
    }

    fn start_burst(&mut self, burst: Burst, now: Instant) {
        if !self.active() {
            return;
        }
        let total = match burst {
            Burst::Hop => HOP_STEPS,
            Burst::Sparkle => SPARKLE_STEPS,
        };
        self.burst = Some(burst);
        // O primeiro quadro já mostra o efeito, em vez de gastar um frame
        // idêntico ao repouso.
        self.burst_left = total.saturating_sub(1);
        self.frame = self.frame.wrapping_add(1);
        self.blink_left = 0;
        self.last_step = now;
    }

    fn interval(&self) -> Option<Duration> {
        if !self.active() {
            return None;
        }
        if self.burst.is_some() {
            return Some(STEP_BURST);
        }
        if self.blink_left > 0 {
            return Some(STEP_BLINK);
        }
        match self.context {
            Some(BotStatus::Working) => Some(STEP_WORKING),
            Some(BotStatus::Preparing) => Some(STEP_PREPARING),
            Some(BotStatus::Blocked) => Some(STEP_WAITING),
            None => Some(STEP_MASCOT),
            _ => None,
        }
    }

    fn can_blink(&self) -> bool {
        !matches!(
            self.context,
            Some(BotStatus::Failed) | Some(BotStatus::Unknown)
        )
    }

    /// Próximo instante em que o desenho realmente muda. `None` significa que
    /// o laço pode dormir no timeout normal sem custo de animação.
    pub fn next_deadline(&self) -> Option<Instant> {
        if let Some(interval) = self.interval() {
            return Some(self.last_step + interval);
        }
        if self.active()
            && self.can_blink()
            && matches!(self.context, Some(BotStatus::Idle) | Some(BotStatus::Done))
        {
            return Some(self.next_blink);
        }
        None
    }

    /// Avança o relógio. Devolve `true` apenas quando o conteúdo visual muda.
    pub fn advance(&mut self, now: Instant) -> bool {
        if !self.active() {
            return false;
        }
        let Some(interval) = self.interval() else {
            if self.can_blink() && now >= self.next_blink {
                self.frame = self.frame.wrapping_add(1);
                self.last_step = now;
                self.blink_left = 1;
                self.next_blink = now + BLINK_EVERY;
                return true;
            }
            return false;
        };
        if now.duration_since(self.last_step) < interval {
            return false;
        }
        self.frame = self.frame.wrapping_add(1);
        self.last_step = now;
        if self.burst.is_some() {
            self.burst_left = self.burst_left.saturating_sub(1);
            if self.burst_left == 0 {
                self.burst = None;
                self.next_blink = now + BLINK_EVERY;
            }
        } else if self.blink_left > 0 {
            self.blink_left -= 1;
        } else if self.can_blink() && now >= self.next_blink {
            self.blink_left = 1;
            self.next_blink = now + BLINK_EVERY;
        }
        true
    }

    /// Pose do bot selecionado (ou `None` para o mascote do estado vazio).
    pub fn pose(&self, status: Option<BotStatus>) -> Pose {
        if !self.active() {
            return Pose::default();
        }
        let mut pose = Pose {
            blink: self.blink_left > 0,
            ..Pose::default()
        };
        if let Some(burst) = self.burst {
            let total = match burst {
                Burst::Hop => HOP_STEPS,
                Burst::Sparkle => SPARKLE_STEPS,
            };
            let progress = total.saturating_sub(self.burst_left);
            match burst {
                Burst::Hop => {
                    pose.hop = u8::from(matches!(progress, 1 | 2 | 4));
                }
                Burst::Sparkle => {
                    pose.fx = Fx::Sparkle(progress % 4);
                }
            }
            return pose;
        }
        match status {
            Some(BotStatus::Working) => {
                let phase = (self.frame % 8) as u8;
                pose.hop = u8::from(matches!(phase, 2 | 3));
                pose.fx = Fx::Working((self.frame % 4) as u8);
            }
            Some(BotStatus::Preparing) => {
                let phase = (self.frame % 6) as u8;
                pose.hop = u8::from(phase == 2);
                pose.fx = Fx::Working(phase / 2);
            }
            // Espera pede atenção, mas sem piscar nem esconder o badge.
            Some(BotStatus::Blocked) => {
                pose.fx = Fx::Alert((self.frame % 2) as u8);
            }
            Some(BotStatus::Done) => {
                pose.fx = Fx::Sparkle(1);
            }
            None => {
                let phase = (self.frame % 4) as u8;
                pose.hop = u8::from(matches!(phase, 1 | 2));
                pose.fx = Fx::Sparkle((self.frame % 4) as u8);
            }
            Some(BotStatus::Idle | BotStatus::Failed | BotStatus::Unknown) => {}
        }
        pose
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(base: Instant, millis: u64) -> Instant {
        base + Duration::from_millis(millis)
    }

    #[test]
    fn desligado_nao_agenda_nem_avanca() {
        let base = Instant::now();
        let mut animation = Animation::new(false, base);
        assert!(!animation.is_enabled());
        animation.set_context(Some(BotStatus::Working), base);
        animation.request_hop(base);
        assert!(animation.next_deadline().is_none());
        assert!(!animation.advance(at(base, 10_000)));
        assert_eq!(animation.pose(Some(BotStatus::Working)), Pose::default());
    }

    #[test]
    fn foco_perdido_pausa_e_retomada_reagenda() {
        let base = Instant::now();
        let mut animation = Animation::new(true, base);
        animation.set_context(Some(BotStatus::Working), base);
        assert!(animation.next_deadline().is_some());
        animation.set_focused(false, base);
        assert!(animation.next_deadline().is_none());
        assert!(!animation.advance(at(base, 1_000)));
        animation.set_focused(true, at(base, 1_000));
        assert_eq!(
            animation.next_deadline(),
            Some(at(base, 1_000) + STEP_WORKING)
        );
    }

    #[test]
    fn working_avanca_no_ritmo_e_mostra_movimento() {
        let base = Instant::now();
        let mut animation = Animation::new(true, base);
        animation.set_context(Some(BotStatus::Working), base);
        assert!(!animation.advance(at(base, 100)));
        assert!(animation.advance(at(base, 240)));
        let pose = animation.pose(Some(BotStatus::Working));
        assert!(matches!(pose.fx, Fx::Working(_)));
    }

    #[test]
    fn done_dispara_brilho_limitado_e_depois_para() {
        let base = Instant::now();
        let mut animation = Animation::new(true, base);
        animation.set_context(Some(BotStatus::Done), base);
        let mut frames = 0;
        for step in 1..=SPARKLE_STEPS as u64 {
            if animation.advance(at(base, step * STEP_BURST.as_millis() as u64)) {
                frames += 1;
            }
        }
        assert!(frames >= SPARKLE_STEPS as usize - 1);
        assert!(animation.burst.is_none());
        // Depois do brilho, só resta o piscar ocasional.
        let deadline = animation.next_deadline().expect("piscar agendado");
        assert!(deadline >= at(base, 3_000));
    }

    #[test]
    fn idle_pisca_uma_vez_por_ciclo() {
        let base = Instant::now();
        let mut animation = Animation::new(true, base);
        animation.set_context(Some(BotStatus::Idle), base);
        assert_eq!(animation.next_deadline(), Some(base + BLINK_EVERY));
        assert!(animation.advance(base + BLINK_EVERY));
        assert!(animation.pose(Some(BotStatus::Idle)).blink);
        assert!(animation.advance(base + BLINK_EVERY + STEP_BLINK));
        assert!(!animation.pose(Some(BotStatus::Idle)).blink);
        assert_eq!(
            animation.next_deadline(),
            Some(base + BLINK_EVERY + BLINK_EVERY)
        );
    }

    #[test]
    fn falha_e_desconhecido_nao_animam() {
        let base = Instant::now();
        for status in [BotStatus::Failed, BotStatus::Unknown] {
            let mut animation = Animation::new(true, base);
            animation.set_context(Some(status), base);
            assert!(animation.next_deadline().is_none());
            assert!(!animation.advance(at(base, 5_000)));
            assert_eq!(animation.pose(Some(status)), Pose::default());
        }
    }

    #[test]
    fn pulinho_de_selecao_tem_quadros_limitados() {
        let base = Instant::now();
        let mut animation = Animation::new(true, base);
        animation.request_hop(base);
        assert_eq!(animation.pose(None).hop, 1);
        let mut hops = 0;
        for step in 1..=HOP_STEPS as u64 {
            animation.advance(at(base, step * 110));
            hops += u32::from(animation.pose(None).hop);
        }
        assert!(hops > 0);
        assert!(animation.burst.is_none());
    }
}
