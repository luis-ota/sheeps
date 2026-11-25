//! Registro único de comandos, atalhos e metadados para palette/ajuda/rodapé.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandId {
    NavigateDown,
    NavigateUp,
    Open,
    Attach,
    Observe,
    Detach,
    Search,
    Palette,
    Goto,
    Help,
    Menu,
    ToggleSidebar,
    SidebarWider,
    SidebarNarrower,
    SidebarReset,
    ToggleWorkspace,
    ToggleThread,
    ScrollUp,
    ScrollDown,
    PageUp,
    PageDown,
    Top,
    Bottom,
    CopySelection,
    Approve,
    Reject,
    CloseOverlay,
    Quit,
    RetryConnection,
    MarkSeen,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandContext {
    Global,
    Navigate,
    Observe,
    Attach,
    Approval,
}

#[derive(Debug, Clone, Copy)]
pub struct Command {
    pub id: CommandId,
    pub category: &'static str,
    pub label: &'static str,
    pub shortcut: &'static str,
    pub context: CommandContext,
}

pub const COMMANDS: [Command; 30] = [
    Command {
        id: CommandId::NavigateDown,
        category: "navigation",
        label: "next sheep",
        shortcut: "↓ / j",
        context: CommandContext::Navigate,
    },
    Command {
        id: CommandId::NavigateUp,
        category: "navigation",
        label: "previous sheep",
        shortcut: "↑ / k",
        context: CommandContext::Navigate,
    },
    Command {
        id: CommandId::Open,
        category: "navigation",
        label: "open and attach",
        shortcut: "enter / double click",
        context: CommandContext::Navigate,
    },
    Command {
        id: CommandId::Attach,
        category: "terminal",
        label: "attach input",
        shortcut: "a",
        context: CommandContext::Navigate,
    },
    Command {
        id: CommandId::Observe,
        category: "terminal",
        label: "observe terminal",
        shortcut: "ctrl+b t",
        context: CommandContext::Navigate,
    },
    Command {
        id: CommandId::Detach,
        category: "terminal",
        label: "back to navigation",
        shortcut: "ctrl+b esc",
        context: CommandContext::Attach,
    },
    Command {
        id: CommandId::Search,
        category: "navigation",
        label: "search sheep",
        shortcut: "/",
        context: CommandContext::Navigate,
    },
    Command {
        id: CommandId::Palette,
        category: "navigation",
        label: "command palette",
        shortcut: "ctrl+k / ctrl+b k",
        context: CommandContext::Global,
    },
    Command {
        id: CommandId::Goto,
        category: "navigation",
        label: "go to sheep",
        shortcut: "ctrl+b g",
        context: CommandContext::Global,
    },
    Command {
        id: CommandId::Help,
        category: "interface",
        label: "help and shortcuts",
        shortcut: "?",
        context: CommandContext::Global,
    },
    Command {
        id: CommandId::Menu,
        category: "interface",
        label: "context menu",
        shortcut: "ctrl+b m",
        context: CommandContext::Global,
    },
    Command {
        id: CommandId::ToggleSidebar,
        category: "interface",
        label: "show/hide pastures",
        shortcut: "ctrl+b b",
        context: CommandContext::Global,
    },
    Command {
        id: CommandId::SidebarWider,
        category: "interface",
        label: "widen sidebar",
        shortcut: "ctrl+b ]",
        context: CommandContext::Global,
    },
    Command {
        id: CommandId::SidebarNarrower,
        category: "interface",
        label: "narrow sidebar",
        shortcut: "ctrl+b [",
        context: CommandContext::Global,
    },
    Command {
        id: CommandId::SidebarReset,
        category: "interface",
        label: "restore sidebar width",
        shortcut: "ctrl+b \\",
        context: CommandContext::Global,
    },
    Command {
        id: CommandId::ToggleWorkspace,
        category: "navigation",
        label: "expand pasture",
        shortcut: "enter",
        context: CommandContext::Navigate,
    },
    Command {
        id: CommandId::ToggleThread,
        category: "navigation",
        label: "expand conversation",
        shortcut: "enter",
        context: CommandContext::Navigate,
    },
    Command {
        id: CommandId::ScrollUp,
        category: "terminal",
        label: "scroll one line up",
        shortcut: "↑ / wheel",
        context: CommandContext::Observe,
    },
    Command {
        id: CommandId::ScrollDown,
        category: "terminal",
        label: "scroll one line down",
        shortcut: "↓ / wheel",
        context: CommandContext::Observe,
    },
    Command {
        id: CommandId::PageUp,
        category: "terminal",
        label: "scroll one page up",
        shortcut: "pgup",
        context: CommandContext::Observe,
    },
    Command {
        id: CommandId::PageDown,
        category: "terminal",
        label: "scroll one page down",
        shortcut: "pgdn",
        context: CommandContext::Observe,
    },
    Command {
        id: CommandId::Top,
        category: "terminal",
        label: "go to top",
        shortcut: "home",
        context: CommandContext::Observe,
    },
    Command {
        id: CommandId::Bottom,
        category: "terminal",
        label: "go to bottom",
        shortcut: "end",
        context: CommandContext::Observe,
    },
    Command {
        id: CommandId::CopySelection,
        category: "terminal",
        label: "copy selection",
        shortcut: "y",
        context: CommandContext::Observe,
    },
    Command {
        id: CommandId::Approve,
        category: "approval",
        label: "approve action",
        shortcut: "a",
        context: CommandContext::Approval,
    },
    Command {
        id: CommandId::Reject,
        category: "approval",
        label: "reject action",
        shortcut: "d",
        context: CommandContext::Approval,
    },
    Command {
        id: CommandId::CloseOverlay,
        category: "interface",
        label: "close overlay",
        shortcut: "esc",
        context: CommandContext::Global,
    },
    Command {
        id: CommandId::Quit,
        category: "interface",
        label: "leave sheeps",
        shortcut: "ctrl+b q",
        context: CommandContext::Global,
    },
    Command {
        id: CommandId::RetryConnection,
        category: "interface",
        label: "retry connection",
        shortcut: "r",
        context: CommandContext::Global,
    },
    Command {
        id: CommandId::MarkSeen,
        category: "navigation",
        label: "mark as read",
        shortcut: "m",
        context: CommandContext::Navigate,
    },
];

pub const MENU_COMMANDS: [CommandId; 6] = [
    CommandId::Attach,
    CommandId::Observe,
    CommandId::Search,
    CommandId::Palette,
    CommandId::MarkSeen,
    CommandId::Quit,
];

pub fn command(id: CommandId) -> &'static Command {
    COMMANDS
        .iter()
        .find(|command| command.id == id)
        .expect("command existe no registry")
}

pub fn available(context: CommandContext) -> Vec<&'static Command> {
    COMMANDS
        .iter()
        .filter(|command| command.context == context || command.context == CommandContext::Global)
        .collect()
}

pub fn resolve(event: KeyEvent, context: CommandContext) -> Option<CommandId> {
    if !event.is_press() {
        return None;
    }
    let plain = event.modifiers.difference(KeyModifiers::SHIFT).is_empty();
    let ctrl = event.modifiers.contains(KeyModifiers::CONTROL);
    match (event.code, context, ctrl, plain) {
        (KeyCode::Down, CommandContext::Navigate, _, _) => Some(CommandId::NavigateDown),
        (KeyCode::Up, CommandContext::Navigate, _, _) => Some(CommandId::NavigateUp),
        (KeyCode::Char('j'), CommandContext::Navigate, false, true) => {
            Some(CommandId::NavigateDown)
        }
        (KeyCode::Char('k'), CommandContext::Navigate, false, true) => Some(CommandId::NavigateUp),
        (KeyCode::Enter, CommandContext::Navigate, false, true) => Some(CommandId::Open),
        (KeyCode::Char('a'), CommandContext::Navigate | CommandContext::Observe, false, true) => {
            Some(CommandId::Attach)
        }
        (KeyCode::Char('/'), CommandContext::Navigate | CommandContext::Observe, false, _) => {
            Some(CommandId::Search)
        }
        (KeyCode::Char('?'), CommandContext::Navigate | CommandContext::Observe, false, _) => {
            Some(CommandId::Help)
        }
        (KeyCode::Char('m'), CommandContext::Navigate, false, true) => Some(CommandId::MarkSeen),
        (KeyCode::Char('r'), CommandContext::Navigate | CommandContext::Observe, false, true) => {
            Some(CommandId::RetryConnection)
        }
        (KeyCode::Up, CommandContext::Observe, _, _) => Some(CommandId::ScrollUp),
        (KeyCode::Down, CommandContext::Observe, _, _) => Some(CommandId::ScrollDown),
        (KeyCode::PageUp, CommandContext::Observe, _, _) => Some(CommandId::PageUp),
        (KeyCode::PageDown, CommandContext::Observe, _, _) => Some(CommandId::PageDown),
        (KeyCode::Home, CommandContext::Observe, _, _) => Some(CommandId::Top),
        (KeyCode::End, CommandContext::Observe, _, _) => Some(CommandId::Bottom),
        (KeyCode::Char('k'), CommandContext::Observe, true, _) => Some(CommandId::Palette),
        (KeyCode::Char('?'), CommandContext::Attach, _, _) => Some(CommandId::Help),
        (KeyCode::Char('a'), CommandContext::Approval, false, true) => Some(CommandId::Approve),
        (KeyCode::Char('d'), CommandContext::Approval, false, true) => Some(CommandId::Reject),
        // Em attach, `Esc` pertence ao CLI; overlays tratam o próprio `Esc`.
        (KeyCode::Esc, CommandContext::Attach, _, _) => None,
        (KeyCode::Esc, _, false, _) => Some(CommandId::CloseOverlay),
        _ => None,
    }
}

/// Resolve o prefixo `Ctrl+B` e o comando seguinte. `None` consome apenas o
/// prefixo; `Some(None)` consome uma combinação inválida sem roubar a tecla.
pub fn resolve_prefixed(event: KeyEvent) -> Option<Option<CommandId>> {
    if !event.is_press() {
        return None;
    }
    Some(match event.code {
        KeyCode::Char('n') => Some(CommandId::NavigateDown),
        KeyCode::Char('t') => Some(CommandId::Observe),
        KeyCode::Esc => Some(CommandId::Detach),
        KeyCode::Char('g') => Some(CommandId::Goto),
        KeyCode::Char('k') => Some(CommandId::Palette),
        KeyCode::Char('m') => Some(CommandId::Menu),
        KeyCode::Char('b') => Some(CommandId::ToggleSidebar),
        KeyCode::Char('[') => Some(CommandId::SidebarNarrower),
        KeyCode::Char(']') => Some(CommandId::SidebarWider),
        KeyCode::Char('\\') => Some(CommandId::SidebarReset),
        KeyCode::Char('q') => Some(CommandId::Quit),
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: KeyCode, modifiers: KeyModifiers) -> KeyEvent {
        KeyEvent::new(code, modifiers)
    }

    #[test]
    fn todo_texto_de_comando_e_minusculo() {
        for entry in &COMMANDS {
            for (field, value) in [
                ("category", entry.category),
                ("label", entry.label),
                ("shortcut", entry.shortcut),
            ] {
                assert!(
                    !value.chars().any(char::is_uppercase),
                    "{field} precisa ser minúsculo: {value:?}"
                );
            }
        }
    }

    #[test]
    fn registry_e_unico_e_sem_ids_duplicados() {
        let mut ids: Vec<_> = COMMANDS.iter().map(|entry| entry.id).collect();
        let total = ids.len();
        ids.sort_by_key(|id| format!("{id:?}"));
        ids.dedup();
        assert_eq!(ids.len(), total);
    }

    #[test]
    fn attach_nao_rouba_esc_q() {
        assert_eq!(
            resolve(
                key(KeyCode::Esc, KeyModifiers::NONE),
                CommandContext::Attach
            ),
            None
        );
        assert_eq!(
            resolve(
                key(KeyCode::Char('q'), KeyModifiers::NONE),
                CommandContext::Attach
            ),
            None
        );
        assert_eq!(
            resolve_prefixed(key(KeyCode::Esc, KeyModifiers::CONTROL)),
            Some(Some(CommandId::Detach))
        );
    }

    #[test]
    fn prefixo_aceita_teclas_sem_ctrl_e_atalhos_de_largura() {
        assert_eq!(
            resolve_prefixed(key(KeyCode::Char(']'), KeyModifiers::NONE)),
            Some(Some(CommandId::SidebarWider))
        );
        assert_eq!(
            resolve_prefixed(key(KeyCode::Char('['), KeyModifiers::NONE)),
            Some(Some(CommandId::SidebarNarrower))
        );
        assert_eq!(
            resolve_prefixed(key(KeyCode::Char('\\'), KeyModifiers::NONE)),
            Some(Some(CommandId::SidebarReset))
        );
        assert_eq!(
            resolve_prefixed(key(KeyCode::Char('n'), KeyModifiers::CONTROL)),
            Some(Some(CommandId::NavigateDown))
        );
        assert_eq!(
            resolve_prefixed(key(KeyCode::Char('x'), KeyModifiers::NONE)),
            Some(None)
        );
    }

    #[test]
    fn teclas_de_release_sao_ignoradas() {
        let event = KeyEvent::new_with_kind(
            KeyCode::Char('a'),
            KeyModifiers::NONE,
            crossterm::event::KeyEventKind::Release,
        );
        assert_eq!(resolve(event, CommandContext::Navigate), None);
    }
}
