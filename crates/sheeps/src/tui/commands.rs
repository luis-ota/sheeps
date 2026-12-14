//! Single command registry, shortcuts and metadata for palette/help/footer.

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
    AppMenu,
    DetachTui,
    Settings,
    Integrations,
    Reload,
    About,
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
    Approve,
    Reject,
    CloseOverlay,
    Quit,
    RetryConnection,
    MarkSeen,
    Canvas,
    Capataz,
    Accounts,
    Memory,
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

pub const COMMANDS: [Command; 39] = [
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
        shortcut: "{leader} t",
        context: CommandContext::Navigate,
    },
    Command {
        id: CommandId::Detach,
        category: "terminal",
        label: "back to navigation",
        shortcut: "{leader} esc",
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
        shortcut: "ctrl+k / {leader} k",
        context: CommandContext::Global,
    },
    Command {
        id: CommandId::Goto,
        category: "navigation",
        label: "go to sheep",
        shortcut: "{leader} g",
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
        shortcut: "{leader} m",
        context: CommandContext::Global,
    },
    Command {
        id: CommandId::AppMenu,
        category: "interface",
        label: "menu",
        shortcut: "f10",
        context: CommandContext::Global,
    },
    Command {
        id: CommandId::DetachTui,
        category: "session",
        label: "detach",
        shortcut: "{leader} d",
        context: CommandContext::Global,
    },
    Command {
        id: CommandId::Settings,
        category: "interface",
        label: "settings",
        shortcut: "{leader} ,",
        context: CommandContext::Global,
    },
    Command {
        id: CommandId::Integrations,
        category: "interface",
        label: "integrations",
        shortcut: "{leader} i",
        context: CommandContext::Global,
    },
    Command {
        id: CommandId::Reload,
        category: "session",
        label: "reload",
        shortcut: "{leader} r",
        context: CommandContext::Global,
    },
    Command {
        id: CommandId::About,
        category: "interface",
        label: "about",
        shortcut: "{leader} a",
        context: CommandContext::Global,
    },
    Command {
        id: CommandId::ToggleSidebar,
        category: "interface",
        label: "show/hide pastures",
        shortcut: "{leader} b",
        context: CommandContext::Global,
    },
    Command {
        id: CommandId::SidebarWider,
        category: "interface",
        label: "widen sidebar",
        shortcut: "{leader} ]",
        context: CommandContext::Global,
    },
    Command {
        id: CommandId::SidebarNarrower,
        category: "interface",
        label: "narrow sidebar",
        shortcut: "{leader} [",
        context: CommandContext::Global,
    },
    Command {
        id: CommandId::SidebarReset,
        category: "interface",
        label: "restore sidebar width",
        shortcut: "{leader} \\",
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
        category: "session",
        label: "quit",
        shortcut: "{leader} q",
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
    Command {
        id: CommandId::Canvas,
        category: "navigation",
        label: "open canvas",
        shortcut: "{leader} c",
        context: CommandContext::Global,
    },
    Command {
        id: CommandId::Capataz,
        category: "capataz",
        label: "open capataz bento",
        shortcut: "c",
        context: CommandContext::Global,
    },
    Command {
        id: CommandId::Accounts,
        category: "accounts",
        label: "accounts and pools",
        shortcut: "{leader} p",
        context: CommandContext::Global,
    },
    Command {
        id: CommandId::Memory,
        category: "memory",
        label: "memory and review",
        shortcut: "{leader} y",
        context: CommandContext::Global,
    },
];

/// Visible top menu, in presentation order. Detach is the primary action.
pub const APP_MENU_COMMANDS: [CommandId; 8] = [
    CommandId::DetachTui,
    CommandId::Quit,
    CommandId::Settings,
    CommandId::Integrations,
    CommandId::Reload,
    CommandId::Help,
    CommandId::About,
    CommandId::Canvas,
];

pub fn command(id: CommandId) -> &'static Command {
    COMMANDS
        .iter()
        .find(|command| command.id == id)
        .expect("command exists in the registry")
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
        (KeyCode::Char('c'), CommandContext::Navigate | CommandContext::Observe, false, true) => {
            Some(CommandId::Capataz)
        }
        (KeyCode::Up, CommandContext::Observe, _, _) => Some(CommandId::ScrollUp),
        (KeyCode::Down, CommandContext::Observe, _, _) => Some(CommandId::ScrollDown),
        (KeyCode::PageUp, CommandContext::Observe, _, _) => Some(CommandId::PageUp),
        (KeyCode::PageDown, CommandContext::Observe, _, _) => Some(CommandId::PageDown),
        (KeyCode::Home, CommandContext::Observe, _, _) => Some(CommandId::Top),
        (KeyCode::End, CommandContext::Observe, _, _) => Some(CommandId::Bottom),
        (KeyCode::Char('k'), CommandContext::Navigate | CommandContext::Observe, true, _) => {
            Some(CommandId::Palette)
        }
        (KeyCode::F(10), _, false, _) => Some(CommandId::AppMenu),
        (KeyCode::Char('a'), CommandContext::Approval, false, true) => Some(CommandId::Approve),
        (KeyCode::Char('d'), CommandContext::Approval, false, true) => Some(CommandId::Reject),
        // In attach, `Esc` belongs to the CLI; overlays handle their own `Esc`.
        (KeyCode::Esc, CommandContext::Attach, _, _) => None,
        (KeyCode::Esc, _, false, _) => Some(CommandId::CloseOverlay),
        _ => None,
    }
}

/// Resolve the command after the configured leader. `None` consumes only the
/// leader; `Some(None)` consumes an invalid combination without stealing the key.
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
        KeyCode::Char('c') => Some(CommandId::Canvas),
        KeyCode::Char('q') => Some(CommandId::Quit),
        KeyCode::Char('d') => Some(CommandId::DetachTui),
        KeyCode::Char(',') => Some(CommandId::Settings),
        KeyCode::Char('i') => Some(CommandId::Integrations),
        KeyCode::Char('r') => Some(CommandId::Reload),
        KeyCode::Char('a') => Some(CommandId::About),
        KeyCode::Char('p') => Some(CommandId::Accounts),
        KeyCode::Char('y') => Some(CommandId::Memory),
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
    fn every_command_text_is_lowercase() {
        for entry in &COMMANDS {
            for (field, value) in [
                ("category", entry.category),
                ("label", entry.label),
                ("shortcut", entry.shortcut),
            ] {
                assert!(
                    !value.chars().any(char::is_uppercase),
                    "{field} must be lowercase: {value:?}"
                );
            }
        }
    }

    #[test]
    fn registry_is_unique_and_without_duplicate_ids() {
        let mut ids: Vec<_> = COMMANDS.iter().map(|entry| entry.id).collect();
        let total = ids.len();
        ids.sort_by_key(|id| format!("{id:?}"));
        ids.dedup();
        assert_eq!(ids.len(), total);
    }

    #[test]
    fn attach_does_not_steal_esc_q() {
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
    fn prefix_accepts_keys_without_ctrl_and_width_shortcuts() {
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
    fn app_menu_puts_detach_first_and_quit_second() {
        assert_eq!(APP_MENU_COMMANDS[0], CommandId::DetachTui);
        assert_eq!(APP_MENU_COMMANDS[1], CommandId::Quit);
        for id in APP_MENU_COMMANDS {
            assert!(COMMANDS.iter().any(|entry| entry.id == id));
        }
    }

    #[test]
    fn f10_opens_the_app_menu_from_every_context() {
        for context in [
            CommandContext::Navigate,
            CommandContext::Observe,
            CommandContext::Attach,
        ] {
            assert_eq!(
                resolve(key(KeyCode::F(10), KeyModifiers::NONE), context),
                Some(CommandId::AppMenu)
            );
        }
    }

    #[test]
    fn leader_resolves_session_and_interface_commands() {
        for (code, expected) in [
            (KeyCode::Char('d'), CommandId::DetachTui),
            (KeyCode::Char(','), CommandId::Settings),
            (KeyCode::Char('r'), CommandId::Reload),
            (KeyCode::Char('a'), CommandId::About),
        ] {
            assert_eq!(
                resolve_prefixed(key(code, KeyModifiers::NONE)),
                Some(Some(expected))
            );
        }
    }

    #[test]
    fn release_keys_are_ignored() {
        let event = KeyEvent::new_with_kind(
            KeyCode::Char('a'),
            KeyModifiers::NONE,
            crossterm::event::KeyEventKind::Release,
        );
        assert_eq!(resolve(event, CommandContext::Navigate), None);
    }

    #[test]
    fn ctrl_k_opens_palette_in_navigate_and_observe() {
        assert_eq!(
            resolve(
                key(KeyCode::Char('k'), KeyModifiers::CONTROL),
                CommandContext::Navigate
            ),
            Some(CommandId::Palette)
        );
        assert_eq!(
            resolve(
                key(KeyCode::Char('k'), KeyModifiers::CONTROL),
                CommandContext::Observe
            ),
            Some(CommandId::Palette)
        );
        assert_eq!(
            resolve(
                key(KeyCode::Char('?'), KeyModifiers::NONE),
                CommandContext::Attach
            ),
            None
        );
    }
}
