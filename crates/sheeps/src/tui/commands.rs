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
        category: "navegação",
        label: "próxima ovelha",
        shortcut: "↓ / j",
        context: CommandContext::Navigate,
    },
    Command {
        id: CommandId::NavigateUp,
        category: "navegação",
        label: "ovelha anterior",
        shortcut: "↑ / k",
        context: CommandContext::Navigate,
    },
    Command {
        id: CommandId::Open,
        category: "navegação",
        label: "abrir e anexar",
        shortcut: "enter / duplo clique",
        context: CommandContext::Navigate,
    },
    Command {
        id: CommandId::Attach,
        category: "terminal",
        label: "anexar input",
        shortcut: "a",
        context: CommandContext::Navigate,
    },
    Command {
        id: CommandId::Observe,
        category: "terminal",
        label: "observar terminal",
        shortcut: "ctrl+b t",
        context: CommandContext::Navigate,
    },
    Command {
        id: CommandId::Detach,
        category: "terminal",
        label: "voltar à navegação",
        shortcut: "ctrl+b esc",
        context: CommandContext::Attach,
    },
    Command {
        id: CommandId::Search,
        category: "navegação",
        label: "buscar ovelhas",
        shortcut: "/",
        context: CommandContext::Navigate,
    },
    Command {
        id: CommandId::Palette,
        category: "navegação",
        label: "paleta de comandos",
        shortcut: "ctrl+k / ctrl+b k",
        context: CommandContext::Global,
    },
    Command {
        id: CommandId::Goto,
        category: "navegação",
        label: "ir para ovelha",
        shortcut: "ctrl+b g",
        context: CommandContext::Global,
    },
    Command {
        id: CommandId::Help,
        category: "interface",
        label: "ajuda e atalhos",
        shortcut: "?",
        context: CommandContext::Global,
    },
    Command {
        id: CommandId::Menu,
        category: "interface",
        label: "menu de contexto",
        shortcut: "ctrl+b m",
        context: CommandContext::Global,
    },
    Command {
        id: CommandId::ToggleSidebar,
        category: "interface",
        label: "mostrar/ocultar pastos",
        shortcut: "ctrl+b b",
        context: CommandContext::Global,
    },
    Command {
        id: CommandId::SidebarWider,
        category: "interface",
        label: "alargar barra lateral",
        shortcut: "ctrl+b ]",
        context: CommandContext::Global,
    },
    Command {
        id: CommandId::SidebarNarrower,
        category: "interface",
        label: "estreitar barra lateral",
        shortcut: "ctrl+b [",
        context: CommandContext::Global,
    },
    Command {
        id: CommandId::SidebarReset,
        category: "interface",
        label: "restaurar largura da barra lateral",
        shortcut: "ctrl+b \\",
        context: CommandContext::Global,
    },
    Command {
        id: CommandId::ToggleWorkspace,
        category: "navegação",
        label: "expandir pasto",
        shortcut: "enter",
        context: CommandContext::Navigate,
    },
    Command {
        id: CommandId::ToggleThread,
        category: "navegação",
        label: "expandir conversa",
        shortcut: "enter",
        context: CommandContext::Navigate,
    },
    Command {
        id: CommandId::ScrollUp,
        category: "terminal",
        label: "rolar uma linha acima",
        shortcut: "↑ / roda",
        context: CommandContext::Observe,
    },
    Command {
        id: CommandId::ScrollDown,
        category: "terminal",
        label: "rolar uma linha abaixo",
        shortcut: "↓ / roda",
        context: CommandContext::Observe,
    },
    Command {
        id: CommandId::PageUp,
        category: "terminal",
        label: "rolar uma página acima",
        shortcut: "pgup",
        context: CommandContext::Observe,
    },
    Command {
        id: CommandId::PageDown,
        category: "terminal",
        label: "rolar uma página abaixo",
        shortcut: "pgdn",
        context: CommandContext::Observe,
    },
    Command {
        id: CommandId::Top,
        category: "terminal",
        label: "ir ao início",
        shortcut: "home",
        context: CommandContext::Observe,
    },
    Command {
        id: CommandId::Bottom,
        category: "terminal",
        label: "voltar ao fim",
        shortcut: "end",
        context: CommandContext::Observe,
    },
    Command {
        id: CommandId::CopySelection,
        category: "terminal",
        label: "copiar seleção",
        shortcut: "y",
        context: CommandContext::Observe,
    },
    Command {
        id: CommandId::Approve,
        category: "aprovação",
        label: "aprovar ação",
        shortcut: "a",
        context: CommandContext::Approval,
    },
    Command {
        id: CommandId::Reject,
        category: "aprovação",
        label: "recusar ação",
        shortcut: "d",
        context: CommandContext::Approval,
    },
    Command {
        id: CommandId::CloseOverlay,
        category: "interface",
        label: "fechar sobreposição",
        shortcut: "esc",
        context: CommandContext::Global,
    },
    Command {
        id: CommandId::Quit,
        category: "interface",
        label: "sair do sheeps",
        shortcut: "ctrl+b q",
        context: CommandContext::Global,
    },
    Command {
        id: CommandId::RetryConnection,
        category: "interface",
        label: "tentar reconectar",
        shortcut: "r",
        context: CommandContext::Global,
    },
    Command {
        id: CommandId::MarkSeen,
        category: "navegação",
        label: "marcar como visto",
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
