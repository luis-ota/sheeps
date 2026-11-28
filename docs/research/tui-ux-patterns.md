# UX patterns observed in OpenCode and Herdr TUI

**Date:** 24/11/2026  
**Scope:** OpenCode v2.4.1 and Herdr TUI v0.9.5. The Herdr analyzed is the terminal client that organizes workspaces, tabs, panes and agents — not `herdr-core`.  
**Method:** official documentation, public repositories and visual demonstrations. No practical test or installation of the products was carried out.

## 1. Observed facts

| Area | OpenCode | Herdr TUI |
|---|---|---|
| **Visual hierarchy** | The timeline occupies the main area; the composer is anchored at the bottom, with agent/model on the left and shortcuts on the right. The public code defines a right sidebar of 42 columns, up to 72. [O4][O5] | The left sidebar is the main dashboard: default width of 26 columns, between 18 and 36. Tabs sit at the top; panes below. Workspaces and agents appear in compact two-layer rows. [H1][H5][V1] |
| **Workspaces and tabs** | Tabs can be automatic, always on or off; horizontal or vertical; per directory or global. Indicators show status or numbers. `Ctrl+Tab`, `Ctrl+1..9`, and closing and reopening the last tab are documented. [O1][O3] | Explicit hierarchy: **workspace -> tab -> pane**. A workspace represents a project/task; a tab represents a layout; a pane is a real terminal. Named sessions are separate namespaces, not substitutes for workspaces. [H2] |
| **Agents and sessions** | Session list, agent selector, session pinning, navigation between child sessions, and tabs with `!`, `?`, a spinner or an unread marker. [O2][O5] | Five states: `blocked`, `working`, `done`, `idle`, `unknown`. The state propagates to pane, tab and workspace. Precedence observed in the code: blocked -> done/unseen -> working -> idle/seen -> unknown. [H4][H6] |
| **Input and permissions** | `Enter` sends; while working, it steers the session. `Ctrl+X Enter` queues. `/`, `@` and `!` open commands, mentions and shell. Permission requests appear inline, and the composer stops accepting context while one is pending. [O1][O5] | Explicit modes: **terminal**, **prefix** and **navigate**. In terminal mode, keys go to the pane; the prefix avoids stealing shortcuts from the programs running inside. [H2][H3] |
| **Palette and help** | `Ctrl+P` opens a searchable palette with the view's commands, including settings; suggestions come first and each item shows its group/shortcut. Default leader `Ctrl+X`, with a which-key panel. [O1][O2][O5] | `Ctrl+B` is the prefix; `prefix+?` lists active bindings and allows filtering with `/`. The goto picker `prefix+g` groups agents and terminals by workspace, shows the destination and offers filters `b/w/i/d/a`. [H3] |
| **Mouse** | Configurable capture. The diff viewer lets you click files/folders and use the wheel on the tree; selection can be copied automatically. [O3] | The mouse is the main surface: click a pane/tab/workspace/agent, drag dividers, right-click menu, selection by dragging, double-click on a word and `Ctrl+click` on links. [H1] |
| **Scroll** | Timeline, lists and dialogs have navigation by line, page, start and end. The position after sending can be `bottom` or `keep`; optional scrollbar. [O2][O3] | The wheel moves three lines by default; panes have an interactive scrollbar. In the goto picker, scrolling does not open the destination. Copy mode keeps following output without pausing the process. [H3][H4] |
| **Feedback** | Permissions, tab state, unread, notifications and sounds are distinct events. The v2.4.0 changelog made the new look the default. [O2][O6] | Toasts may delay notifications and are suppressed on the active tab; there is clipboard feedback, per-event sound and clickable notifications. `Done` is tracked per client: viewing it in one client does not clear another client's badge. [H2][H4] |

## 2. Synthesis for sheeps

The recommendations below are syntheses, not literal copies of behavior.

### 2.1 Three spatial levels

```text
Workspace/Pasture -> Session/Tab -> Sheep/Bot
```

- left sidebar for navigation;
- timeline/composer in the center;
- details inspector on the right, on demand only;
- wide screens: sidebar + content;
- medium screens: sidebar as an overlay;
- below ~80 columns: switch between list and detail in a single column.

### 2.2 Two-layer rows

- primary line: sheep, name and state;
- secondary line: workspace, task/tab and age;
- stable order per workspace;
- the **Needs you** filter prioritizes blocked and done without continuously reordering the main list.

### 2.3 Explicit states

- `working`, `blocked`, `done`, `idle`, `unknown`;
- propagate the aggregation to the workspace;
- combine **color + shape + text**;
- `done` clears only after inspection;
- animation is never the only evidence of state.

### 2.4 Persistent session versus tab

- a tab is only a view of a session;
- closing a tab does not end the bot;
- a workspace groups projects;
- a tab groups open sessions;
- reopen the last session and pin frequent sessions.

### 2.5 Anchored composer

- `Enter` sends;
- `Shift+Enter` inserts a newline;
- if the bot is working, show an explicit **Send / Steer / Queue** selector;
- do not silently change the meaning of `Enter`;
- a permission request takes focus inline and blocks the composer until a decision is made;
- actions: **Allow once / Always / Reject**.

### 2.6 Single command registry

- the palette, `/commands`, context menus and shortcuts call the same commands;
- group by category;
- highlight suggestions;
- show shortcuts;
- fuzzy search;
- use a prefix when there is an embedded terminal, so keys are not stolen.

### 2.7 Mouse and keyboard parity

- click selects;
- `Enter` opens details;
- right-click opens the context menu;
- the wheel scrolls only the region under the cursor;
- the scrollbar accepts click and drag;
- text selection copies without triggering the row;
- every mouse action has a keyboard equivalent.

### 2.8 Scroll contract

- the timeline follows the end while the user does not scroll up;
- when scrolling, show `↓ N new`;
- `End` resumes following;
- sidebar, details and timeline have independent scroll;
- updates do not shift the selection or move rows under the cursor.

### 2.9 Non-blocking feedback

- notify only background events;
- a short delay of ~300–1000 ms avoids flashes;
- a clickable toast leads to the bot;
- fixed-width sheep sprite;
- avoid multiple emojis or large ASCII art on every row;
- animate at most working or selection;
- allow motion to be turned off.

### 2.10 Progressive details

- sidebar: identity, state and location;
- inspector: model, current task, last activity, costs, errors and actions;
- `Esc` returns, preserving position and scroll;
- errors offer **Details / Copy / Retry**.

## 3. Design tension: 8x3 sheep versus compact list

The user provided a face of **8 columns by 3 rows**, with accessories. The pattern observed in OpenCode/Herdr favors compact one- or two-layer rows.

Options to study:

1. **Mini sprite in the sidebar:** a 1–2 cell representation, with name and text state.
2. **Full face in cards/detail:** use the 8x3 art and the accessories.
3. **Compact two-row face:** derived from the original face, preserving eyes and outline.
4. **Expansion on selection:** mini row in the sidebar; full face in the inspector.

Initial recommendation: **mini sprite in the sidebar and the 8x3 face in the detail/card**. The final decision depends on a readability test at 80 columns.

## 4. Implications for the current direction

- The sheeps TUI should have a left sidebar, central content and an optional inspector.
- Workspace/Pasture and Session/Tab are real levels, not just filters.
- The composer must expose Send/Steer/Queue.
- The palette must be the single source of commands.
- Mouse includes click, double click, divider dragging, context menu and regional scroll.
- The done/unknown states need their own semantics, independent of the Core's `idle`.
- The sheep is the identity; the text badge is the state.

## 5. Sources

All accessed on **24/11/2026**.

### OpenCode

- [O1] [TUI and input flows](https://opencode.ai/docs/tui/)
- [O2] [Keybinds, tabs, scroll and which-key](https://opencode.ai/docs/keybinds/)
- [O3] [Configuration of sidebar, tabs, mouse and scroll](https://opencode.ai/docs/cli/config/)
- [O4] [Official Terminal page](https://opencode.ai/terminal)
- [O5] Public repository: [layout](https://github.com/anomalyco/opencode/blob/dev/packages/tui/src/ui/layout.ts), [sidebar](https://github.com/anomalyco/opencode/blob/dev/packages/tui/src/routes/session/sidebar.tsx), [tabs](https://github.com/anomalyco/opencode/blob/dev/packages/tui/src/component/session-tabs.tsx), [palette](https://github.com/anomalyco/opencode/blob/dev/packages/tui/src/component/command-palette.tsx)
- [O6] [Changelog v2.4.0](https://opencode.ai/changelog/v2.4.0)
- [O7] [Official stills](https://opencode.ai/press)

### Herdr TUI

- [H1] [Quick start and mouse](https://herdr.dev/tui/docs/quick-start/)
- [H2] [Concepts and states](https://herdr.dev/tui/docs/concepts/)
- [H3] [Keyboard, goto picker and copy mode](https://herdr.dev/tui/docs/keyboard/)
- [H4] [Agents](https://herdr.dev/tui/docs/agents/) and [configuration](https://herdr.dev/tui/docs/configuration/)
- [H5] [Release v0.9.5](https://github.com/herdrdev/herdr/releases/tag/v0.9.5)
- [H6] Public repository: [sidebar](https://github.com/herdrdev/herdr/blob/master/src/ui/sidebar.rs) and [state aggregation](https://github.com/herdrdev/herdr/blob/master/src/workspace/aggregate.rs)
- [V1] [Official visual demo](https://herdr.dev/tui/)
