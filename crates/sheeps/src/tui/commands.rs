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
        category: "Navegação",
        label: "Próxima ovelha",
        shortcut: "↓ / j",
        context: CommandContext::Navigate,
    },
    Command {
        id: CommandId::NavigateUp,
        category: "Navegação",
        label: "Ovelha anterior",
        shortcut: "↑ / k",
        context: CommandContext::Navigate,
    },
    Command {
        id: CommandId::Open,
        category: "Navegação",
        label: "Abrir e anexar",
        shortcut: "Enter / duplo clique",
        context: CommandContext::Navigate,
    },
    Command {
        id: CommandId::Attach,
        category: "Terminal",
        label: "Anexar input",
        shortcut: "a",
        context: CommandContext::Navigate,
    },
    Command {
        id: CommandId::Observe,
        category: "Terminal",
        label: "Observar terminal",
        shortcut: "Ctrl+B t",
        context: CommandContext::Navigate,
    },
    Command {
        id: CommandId::Detach,
        category: "Terminal",
        label: "Voltar à navegação",
        shortcut: "Ctrl+B Esc",
        context: CommandContext::Attach,
    },
    Command {
        id: CommandId::Search,
        category: "Navegação",
        label: "Buscar ovelhas",
        shortcut: "/",
        context: CommandContext::Navigate,
    },
    Command {
        id: CommandId::Palette,
        category: "Navegação",
        label: "Paleta de comandos",
        shortcut: "Ctrl+K / Ctrl+B k",
        context: CommandContext::Global,
    },
    Command {
        id: CommandId::Goto,
        category: "Navegação",
        label: "Ir para ovelha",
        shortcut: "Ctrl+B g",
        context: CommandContext::Global,
    },
    Command {
        id: CommandId::Help,
        category: "Interface",
        label: "Ajuda e atalhos",
        shortcut: "?",
        context: CommandContext::Global,
    },
    Command {
        id: CommandId::Menu,
        category: "Interface",
        label: "Menu de contexto",
        shortcut: "Ctrl+B m",
        context: CommandContext::Global,
    },
    Command {
        id: CommandId::ToggleSidebar,
        category: "Interface",
        label: "Mostrar/ocultar pastos",
        shortcut: "Ctrl+B b",
        context: CommandContext::Global,
    },
    Command {
        id: CommandId::SidebarWider,
        category: "Interface",
        label: "Alargar barra lateral",
        shortcut: "Ctrl+B ]",
        context: CommandContext::Global,
    },
    Command {
        id: CommandId::SidebarNarrower,
        category: "Interface",
        label: "Estreitar barra lateral",
        shortcut: "Ctrl+B [",
        context: CommandContext::Global,
    },
    Command {
        id: CommandId::SidebarReset,
        category: "Interface",
        label: "Restaurar largura da barra lateral",
        shortcut: "Ctrl+B \\",
        context: CommandContext::Global,
    },
    Command {
        id: CommandId::ToggleWorkspace,
        category: "Navegação",
        label: "Expandir pasto",
        shortcut: "Enter",
        context: CommandContext::Navigate,
    },
    Command {
        id: CommandId::ToggleThread,
        category: "Navegação",
        label: "Expandir conversa",
        shortcut: "Enter",
        context: CommandContext::Navigate,
    },
    Command {
        id: CommandId::ScrollUp,
        category: "Terminal",
        label: "Rolar uma linha acima",
        shortcut: "↑ / roda",
        context: CommandContext::Observe,
    },
    Command {
        id: CommandId::ScrollDown,
        category: "Terminal",
        label: "Rolar uma linha abaixo",
        shortcut: "↓ / roda",
        context: CommandContext::Observe,
    },
    Command {
        id: CommandId::PageUp,
        category: "Terminal",
        label: "Rolar uma página acima",
        shortcut: "PgUp",
        context: CommandContext::Observe,
    },
    Command {
        id: CommandId::PageDown,
        category: "Terminal",
        label: "Rolar uma página abaixo",
        shortcut: "PgDn",
        context: CommandContext::Observe,
    },
    Command {
        id: CommandId::Top,
        category: "Terminal",
        label: "Ir ao início",
        shortcut: "Home",
        context: CommandContext::Observe,
    },
    Command {
        id: CommandId::Bottom,
        category: "Terminal",
        label: "Voltar ao fim",
        shortcut: "End",
        context: CommandContext::Observe,
    },
    Command {
        id: CommandId::CopySelection,
        category: "Terminal",
        label: "Copiar seleção",
        shortcut: "y",
        context: CommandContext::Observe,
    },
    Command {
        id: CommandId::Approve,
        category: "Aprovação",
        label: "Aprovar ação",
        shortcut: "a",
        context: CommandContext::Approval,
    },
    Command {
        id: CommandId::Reject,
        category: "Aprovação",
        label: "Recusar ação",
        shortcut: "d",
        context: CommandContext::Approval,
    },
    Command {
        id: CommandId::CloseOverlay,
        category: "Interface",
        label: "Fechar sobreposição",
        shortcut: "Esc",
        context: CommandContext::Global,
    },
    Command {
        id: CommandId::Quit,
        category: "Interface",
        label: "Sair do Sheeps",
        shortcut: "Ctrl+B q",
        context: CommandContext::Global,
    },
    Command {
        id: CommandId::RetryConnection,
        category: "Interface",
        label: "Tentar reconectar",
        shortcut: "r",
        context: CommandContext::Global,
    },
    Command {
        id: CommandId::MarkSeen,
        category: "Navegação",
        label: "Marcar como visto",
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
