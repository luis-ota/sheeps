//! Configurable TUI leader key.
//!
//! The leader opens the command prefix and must not collide with the terminal
//! multiplexer used by the operator. The default is `ctrl+space`; it can be
//! overridden by `SHEEPS_LEADER` or by `[ui] leader = "..."` in
//! `config.toml`.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

pub const DEFAULT_LEADER: &str = "ctrl+space";
pub const LEADER_ENV: &str = "SHEEPS_LEADER";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Leader {
    code: KeyCode,
    modifiers: KeyModifiers,
    label: String,
}

impl Default for Leader {
    fn default() -> Self {
        Self {
            code: KeyCode::Char(' '),
            modifiers: KeyModifiers::CONTROL,
            label: DEFAULT_LEADER.to_owned(),
        }
    }
}

impl Leader {
    /// Resolve the effective leader: environment first, then the config file,
    /// then the safe default. Invalid values never break startup.
    pub fn from_env_or_config() -> Self {
        let env = std::env::var(LEADER_ENV).ok();
        let config = read_config_leader();
        Self::resolve(env.as_deref(), config.as_deref())
    }

    pub fn resolve(env: Option<&str>, config: Option<&str>) -> Self {
        env.and_then(Self::parse)
            .or_else(|| config.and_then(Self::parse))
            .unwrap_or_default()
    }

    /// Parse a leader such as `ctrl+space`, `ctrl+b` or `alt+x`.
    /// Returns `None` for empty or unknown combinations.
    pub fn parse(input: &str) -> Option<Self> {
        let input = input.trim();
        if input.is_empty() {
            return None;
        }
        let mut modifiers = KeyModifiers::NONE;
        let mut code = None;
        for token in input.split('+') {
            let token = token.trim().to_ascii_lowercase();
            if token.is_empty() {
                return None;
            }
            match token.as_str() {
                "ctrl" | "control" => modifiers.insert(KeyModifiers::CONTROL),
                "alt" | "opt" | "option" => modifiers.insert(KeyModifiers::ALT),
                "shift" => modifiers.insert(KeyModifiers::SHIFT),
                _ => {
                    if code.is_some() {
                        return None;
                    }
                    code = Some(parse_key(&token)?);
                }
            }
        }
        let code = code?;
        let label = label_for(code, modifiers);
        Some(Self {
            code,
            modifiers,
            label,
        })
    }

    pub fn label(&self) -> &str {
        &self.label
    }

    /// True when the event is exactly the configured leader. Some terminals
    /// encode `ctrl+space` as NUL, so both forms are accepted.
    pub fn matches(&self, key: KeyEvent) -> bool {
        if !key.is_press() {
            return false;
        }
        if key.code == self.code && key.modifiers == self.modifiers {
            return true;
        }
        self.code == KeyCode::Char(' ')
            && self.modifiers == KeyModifiers::CONTROL
            && key.code == KeyCode::Null
            && key.modifiers.contains(KeyModifiers::CONTROL)
    }
}

fn read_config_leader() -> Option<String> {
    let dir = crate::paths::config_dir()?;
    let text = std::fs::read_to_string(dir.join("config.toml")).ok()?;
    let config = sheeps_core::config::SheepsConfig::parse_toml(&text).ok()?;
    config.ui.leader
}

fn parse_key(token: &str) -> Option<KeyCode> {
    let code = match token {
        "space" => KeyCode::Char(' '),
        "esc" | "escape" => KeyCode::Esc,
        "enter" | "return" => KeyCode::Enter,
        "tab" => KeyCode::Tab,
        "backspace" => KeyCode::Backspace,
        "delete" | "del" => KeyCode::Delete,
        "insert" => KeyCode::Insert,
        "home" => KeyCode::Home,
        "end" => KeyCode::End,
        "pageup" | "pgup" => KeyCode::PageUp,
        "pagedown" | "pgdn" => KeyCode::PageDown,
        "up" => KeyCode::Up,
        "down" => KeyCode::Down,
        "left" => KeyCode::Left,
        "right" => KeyCode::Right,
        _ => {
            if let Some(number) = token.strip_prefix('f') {
                let number = number.parse::<u8>().ok()?;
                return (1..=12).contains(&number).then_some(KeyCode::F(number));
            }
            let mut chars = token.chars();
            let ch = chars.next()?;
            if chars.next().is_some() {
                return None;
            }
            KeyCode::Char(ch)
        }
    };
    Some(code)
}

fn label_for(code: KeyCode, modifiers: KeyModifiers) -> String {
    let mut parts = Vec::new();
    if modifiers.contains(KeyModifiers::CONTROL) {
        parts.push("ctrl");
    }
    if modifiers.contains(KeyModifiers::ALT) {
        parts.push("alt");
    }
    if modifiers.contains(KeyModifiers::SHIFT) {
        parts.push("shift");
    }
    let key = match code {
        KeyCode::Char(' ') => "space".to_owned(),
        KeyCode::Char(ch) => ch.to_ascii_lowercase().to_string(),
        KeyCode::Esc => "esc".to_owned(),
        KeyCode::Enter => "enter".to_owned(),
        KeyCode::Tab => "tab".to_owned(),
        KeyCode::Backspace => "backspace".to_owned(),
        KeyCode::Delete => "delete".to_owned(),
        KeyCode::Insert => "insert".to_owned(),
        KeyCode::Home => "home".to_owned(),
        KeyCode::End => "end".to_owned(),
        KeyCode::PageUp => "pageup".to_owned(),
        KeyCode::PageDown => "pagedown".to_owned(),
        KeyCode::Up => "up".to_owned(),
        KeyCode::Down => "down".to_owned(),
        KeyCode::Left => "left".to_owned(),
        KeyCode::Right => "right".to_owned(),
        KeyCode::F(number) => format!("f{number}"),
        other => format!("{other:?}").to_ascii_lowercase(),
    };
    parts.push(key.as_str());
    parts.join("+")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: KeyCode, modifiers: KeyModifiers) -> KeyEvent {
        KeyEvent::new(code, modifiers)
    }

    #[test]
    fn default_leader_is_ctrl_space() {
        let leader = Leader::default();
        assert_eq!(leader.label(), "ctrl+space");
        assert!(leader.matches(key(KeyCode::Char(' '), KeyModifiers::CONTROL)));
        assert!(leader.matches(key(KeyCode::Null, KeyModifiers::CONTROL)));
    }

    #[test]
    fn ctrl_b_is_not_the_default_leader() {
        let leader = Leader::default();
        assert!(!leader.matches(key(KeyCode::Char('b'), KeyModifiers::CONTROL)));
    }

    #[test]
    fn parse_accepts_common_combinations() {
        let leader = Leader::parse("ctrl+b").expect("ctrl+b parses");
        assert_eq!(leader.label(), "ctrl+b");
        assert!(leader.matches(key(KeyCode::Char('b'), KeyModifiers::CONTROL)));
        let alt = Leader::parse("alt+x").expect("alt+x parses");
        assert_eq!(alt.label(), "alt+x");
        let function = Leader::parse("ctrl+f5").expect("function key parses");
        assert_eq!(function.label(), "ctrl+f5");
    }

    #[test]
    fn parse_rejects_invalid_values() {
        assert!(Leader::parse("").is_none());
        assert!(Leader::parse("ctrl+").is_none());
        assert!(Leader::parse("ctrl+unknown").is_none());
        assert!(Leader::parse("ctrl+a+b").is_none());
    }

    #[test]
    fn resolution_prefers_env_then_config_then_default() {
        assert_eq!(
            Leader::resolve(Some("ctrl+b"), Some("alt+x")).label(),
            "ctrl+b"
        );
        assert_eq!(Leader::resolve(None, Some("alt+x")).label(), "alt+x");
        assert_eq!(Leader::resolve(None, None).label(), DEFAULT_LEADER);
        assert_eq!(
            Leader::resolve(Some("nonsense"), Some("alt+x")).label(),
            "alt+x"
        );
    }
}
