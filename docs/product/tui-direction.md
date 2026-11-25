# TUI direction: Sheeps

**Status:** product requirement and interaction study; no implementation.
**Date:** 2026-11-25.
**Direction set by the owner:** a TUI with the finish level of OpenCode and Herdr, fully interactive by mouse and keyboard, with a cute sheep representing each bot.

## 1. goal of the study

Define a terminal-first experience that does not look like an ASCII prototype, but a professional tool for operating agents. The sheep metaphor must give personality without hurting density, legibility or predictability.

The TUI is the main proposed surface. The CLI stays as a complementary layer for automation, scripts, CI and recovery.

## 2. quality references

- **OpenCode:** visual language of a tool for developers, fast navigation, focus on context and commands.
- **Herdr:** multi-agent, workspace and machine view, attach to the real terminal and state-driven operation.
- **Sheeps:** adds sheep, fence, pasture, gate and trace identity to agent control.

The study must look at screenshots and official documentation, without assuming permission to copy assets, brands or code.

## 3. mandatory requirements

### interaction

- mouse selection and navigation;
- keyboard selection and navigation;
- single click to select;
- double click to open details or attach;
- wheel scroll;
- draggable scrollbars or resizable panels, when feasible;
- clickable buttons for approvals and actions;
- clickable tabs with equivalent shortcuts;
- searchable command palette;
- sheep search field;
- immediate visual feedback for hover, focus and selection;
- clickable areas recomputed after resize;
- shortcuts discoverable without memorization.

### information

- sidebar with flock, machines and states;
- main area with a list or cards of sheep;
- details of the selected sheep;
- terminal or event stream;
- gate/approval queue;
- activity and costs;
- badges for engine, pasture, fence and duration;
- textual state, never only color or animation.

### personality

- one distinct, recognizable little sheep per bot;
- expressions and accessories per state;
- discreet animation, no distraction;
- optional pet names, without hiding stable identity;
- pastel palette over a dark background;
- consistent borders, shadows and spacing;
- occasional humor, without infantilizing critical operations.

## 4. proposed information architecture

```text
┌──────────────────────────────────────────────────────────────────────┐
│ sheeps                         laptop · box              ⌘ K          │
├───────────────┬──────────────────────────────────────────────────────┤
│ flock         │ flock         gates         activity                 │
│ ▸ mimosa   ~  │ ┌──────────────┬───────────────────────────────────┐ │
│   pudim    !  │ │              │ mimosa · reviewer                 │ │
│   nuvem    ✓  │ │  little sheep│ opencode · ~/dev/sheeps           │ │
│   bolota   z  │ │              │ fence read · 2m12s                │ │
│   canela   ×  │ │              │───────────────────────────────────│ │
│               │ │              │ reviewing the auth diff           │ │
│ machines      │ │              │ > events and agent output         │ │
│   laptop      │ │              │                                   │ │
│   box         │ └──────────────┴───────────────────────────────────┘ │
├───────────────┴──────────────────────────────────────────────────────┤
│ ↑↓ move · enter open · space pause · a approve · / search · ?         │
└──────────────────────────────────────────────────────────────────────┘
```

### observed and recommended patterns

The OpenCode and Herdr TUI study suggests:

- three levels: **workspace/pasture -> session/tab -> sheep**;
- left sidebar, central content and optional inspector;
- two-layer rows: identity/state and workspace/task/age;
- a **needs you** filter that does not continuously reorder the list;
- a persistent session separate from the open tab;
- an anchored composer with explicit **send / steer / queue**;
- a single command registry for palette, menus and shortcuts;
- independent scroll per panel and timeline follow;
- click, double click, divider drag, context menu and regional scroll;
- progressive details and error actions **details / copy / retry**.

The tension between the 8x3 face and compact lists remains open. The initial recommendation is a mini sprite in the sidebar and the full face in the card/detail. See the [UX patterns study](../research/tui-ux-patterns.md).

## 5. interaction inventory

| element | mouse | keyboard | result |
|---|---|---|---|
| sheep in the sidebar | click | `↑`/`↓`, `j`/`k` | selects and updates the detail |
| sheep card/row | single click | arrows | selects |
| sheep card/row | double click | `enter` | opens the expanded detail |
| terminal | click | `enter` or `a` | focuses/attaches the real terminal |
| approve | click the button | `a` | approves the exact action |
| deny | click the button | `d` | asks for a reason and denies |
| tabs | click | `1`, `2`, `3`, `tab` | switches flock/gates/activity |
| search | click the field | `/` | filters sheep |
| command palette | click the button | `ctrl+k` or `:` | searches commands |
| help | click | `?` | shows shortcuts |
| scroll | wheel | `pgup`/`pgdn`, `ctrl+u`/`ctrl+d` | moves the viewport |
| close overlay | click the X | `esc` | returns to the previous context |
| quit | button | `q` | confirms when there is active work |

## 6. reference face

The owner provided this compact face as visual direction:

```text
██▀▀▀▀██
█▄▀  ▀▄█
▀██▄▄██▀
```

It is the base of every little sheep's identity:

- fixed geometry of **8 columns by 3 rows**;
- terminal cells are not square pixels: use a ratio close to **1:1.6 to 1:2** when translating to SVG or canvas;
- a light outline represents the wool;
- negative spaces form the eyes;
- the central area suggests the muzzle;
- it also works in a terminal without truecolor;
- state badges sit beside it, without cluttering the face;
- scale and expression variations will be studied without losing the silhouette.

Reusable terminal preview: [`docs/assets/sheep-faces.sh`](../assets/sheep-faces.sh). Run `./docs/assets/sheep-faces.sh` or `./docs/assets/sheep-faces.sh --plain`.

## 7. reference accessories

The owner provided these accessories to vary the sheep's personality. They are textual visual references, still without implementation.

### bow

```text
 ▄▀█▀▄
██▀▀▀▀██
█▄▀  ▀▄█
▀██▄▄██▀
```

### crown

```text
 ▄ ▄ ▄
██▀▀▀▀██
█▄▀  ▀▄█
▀██▄▄██▀
```

### flower

```text
    ▄
  ▄▀█▀
██▀▀▀▀██
█▄▀  ▀▄█
▀██▄▄██▀
```

### headphones

```text
 ▄▀▀▀▀▀▀▄
▓██▀▀▀▀██▓
▓█▄▀  ▀▄█▓
 ▀██▄▄██▀
```

### top hat

```text
 ▄▄▄▄▄▄
██▀▀▀▀██
█▄▀  ▀▄█
▀██▄▄██▀
```

### witch hat

```text
   ▄█
 ▄▄▄▄▄▄
██▀▀▀▀██
█▄▀  ▀▄█
▀██▄▄██▀
```

### proposed rules

- at most one accessory per sheep;
- the accessory never replaces the textual state badge;
- the 8-column base face stays recognizable;
- compact versions may omit the accessory on narrow screens;
- color and ornaments are optional for `NO_COLOR` and simple terminals;
- the mapping between accessory and role is a design hypothesis, not a product decision.

| accessory | possible associations to validate |
|---|---|
| bow | reviewer, release-drafter, task finished with care |
| crown | lead sheep, accepted result, coordination role |
| flower | watchdog, monitoring, quiet routine |
| headphones | voice, meetings, event listening — outside the current MVP |
| top hat | release, formal change, presentation work |
| witch hat | incident, night watch, investigation |

## 8. sheep states and expressions

| state | expression | accessory | color |
|---|---|---|---|
| working | alert eyes, smile | motion line or flower | mint |
| needs you | wide eyes | `!` bubble | honey |
| ready | happy eyes | check or bow | green |
| in the pasture | sleepy eyes | `z` | lavender |
| needs help | worried mouth | bandage or `×` | coral |
| unknown | one question mark | `?` | muted |

Animation must never be the only state indication. The badge text is mandatory.

## 9. proposed visual language

- dark green or charcoal background, not pure black;
- cream wool for the sheep;
- face with light skin and dark eyes;
- mint accent for focus and work;
- honey for approvals;
- coral for failures;
- lavender for idleness;
- rounded borders and generous spacing;
- terminal monospace typography;
- visible text, labels and display names lowercase; ids and opaque values preserved;
- minimum width so art and tables do not break;
- compact fallback for narrow terminals;
- `NO_COLOR` support and terminals without truecolor.

## 10. per-character color

Yes, it is feasible to color each cell of the blocks that form the sheep. The TUI can apply foreground and background color per character while keeping the art exactly as drawn.

### verified technical support

- Ratatui 0.30.2 offers ANSI colors, `Color::Indexed(u8)` for 256 colors and `Color::Rgb(u8, u8, u8)` for truecolor.
- `Style` allows setting `fg`, `bg` and modifiers per span, line or cell.
- Crossterm 0.29 offers the same color families for the terminal backend.
- The Ratatui documentation warns that not every terminal supports truecolor and that the Crossterm backend does not reliably downgrade automatically. Sheeps must therefore map color tokens to the supported level.

### proposed palette

| token | hex | use |
|---|---|---|
| wool | `#FCFCF8` | sheep outline and body |
| face | `#5B4536` | eyes and dark details |
| skin | `#E8BAA8` | central face area and muzzle |
| blush | `#F297A6` | bows and pink accessories |
| shadow | `#A5A8A4` | soft shadow of the outer blocks |
| mint | `#8BDDB5` | work, focus and success |
| honey | `#F6CD74` | approval and attention |
| coral | `#F08080` | failure and help |
| lavender | `#BEAAEB` | idleness and rest |
| pasture | `#101814` | main background |
| panel | `#1C2720` | panels and cards |
| ink | `#EBEFE0` | main text |
| muted | `#92A491` | secondary text |

### how to color without changing the silhouette

- `█` of the outer outline: **wool**;
- central face area: **skin** background;
- the two `▀` of the second line: **face**, keeping the eyes dark;
- the central `▄▄` of the third line: **wool**, same color as the fleece;
- `▀` blocks at the ends: **shadow**;
- empty spaces outside the skin area: transparent, letting the panel background show;
- bow: **blush**;
- flower: pink petals and a **honey** center;
- crown: **honey** with light details;
- headphones: **lavender** or **mint**;
- top hat: **face** with a **blush** ribbon;
- witch hat: dark **lavender** with a **mint** ribbon;
- state badge: semantic color, always accompanied by text.

### fallback and accessibility

1. **truecolor:** use the RGB tokens above.
2. **256 colors:** approximate each token with `Color::Indexed`.
3. **16 colors:** use the equivalent light/dark ANSI color.
4. **`NO_COLOR` or a colorless terminal:** keep the art, textual badges and hierarchy through bold/borders.
5. Never use blinking as a state indicator.
6. Check text contrast over panels and wool legibility over the background.
7. Offer a light or high-contrast theme as a future study.

### sources

Consulted on **2026-11-24**. The Context7 quota was unavailable; confirmation came from the official documentation:

- [Ratatui 0.30.2 — Color](https://docs.rs/ratatui/0.30.2/ratatui/style/enum.Color.html)
- [Ratatui 0.30.2 — Style](https://docs.rs/ratatui/0.30.2/ratatui/style/struct.Style.html)
- [Crossterm 0.29 — Color](https://docs.rs/crossterm/0.29.0/crossterm/style/enum.Color.html)

## 11. onboarding surface

The first run is a **separate screen**, not the panel with an empty state. It owns the terminal until the first team exists: no sidebar, no tab bar, no flock list, no gates and no activity log. The flow, copy and configuration keys live in [onboarding and the foreman](onboarding-capataz.md#3-first-run); this section fixes the surface, motion and input.

### 11.1 screen sequence

```text
1 your cli      2 my brain      3 your team
```

The step counter is the only chrome besides the header and the footer. Each step draws exactly one question and one primary action. Bento is the only character on screen and its face changes per state, never to signal a gate.

### 11.2 welcome and arrival

```text
sheeps · first run

        ▄ ▄ ▄
     ██▀▀▀▀██
     █▄▀  ▀▄█
     ▀██▄▄██▀
      bento

   let's configure sheeps
   three steps: your cli, my brain, your team.

   enter start · ? what this is · esc later
```

- the screen starts **empty** except for the header; Bento enters from the left edge of the content area, walking one cell per frame;
- on the third frame it hops once (two frames up, one down), lands, and only then the bubble types out `let's configure sheeps`;
- total motion **<= 1.2 s**; the bubble types at roughly 25 ms per character over a still sheep;
- the action row appears **after** the bubble is complete, so the first thing read is the sentence;
- the arrival runs once per installation and is skipped on every later run.

### 11.3 your cli

```text
sheeps · first run                                      1/3

  which cli do you use most? it will be my brain

  ▸ opencode    authenticated · 78% of sessions in 30d · high
    claude      authenticated · 16% of sessions in 30d
    codex       authenticated · 6% of sessions in 30d
    pi          authenticated · installed today

  ↑↓ choose · enter confirm · r rescan · ? why these · esc defer

  not listed? log in to a supported cli and press r.
```

- the list shows **only authenticated code CLIs** (`codex`, `opencode`, `claude`, `pi` and other supported adapters); an unauthenticated CLI is never a row;
- the preselected row is marked with `▸` and highlighted with the mint accent, never with color alone;
- each row is one line: name, `authenticated`, evidence and confidence; long evidence is truncated, never wrapped;
- with more than 6 rows the list scrolls inside its own region and the footer stays fixed;
- `blocked` replaces the list with install and login commands for the supported CLIs.

### 11.4 my brain

```text
sheeps · first run                                      2/3

  opencode is my brain. pick a model for each size of task.

    simple    [glm-5.3-flash]         cheap and fast, most turns
    medium    [deepseek-v4.1-flash]   default for planning and work
    complex   [deepseek-v4-pro]       long plans, reviews, migrations
    fallback  [claude]                another authenticated cli

  enter accept · 1 2 3 pick · 4 fallback · ? what these mean · esc defer
```

- four rows, always in this order: `simple`, `medium`, `complex`, `fallback`;
- the value sits in brackets so the row is readable without color;
- a selected row gets a `▸` and its value becomes a real click target that opens an inline picker (max 8 visible options, searchable);
- `enter` on the screen accepts all four; `enter` inside the picker accepts one row and returns;
- when there is no fallback, the row reads `fallback  [none]  no fallback cli available` and stays focusable but not confirmable; a CLI that cannot serve the same tiers cannot be chosen as fallback.

### 11.5 activation

```text
sheeps · first run                                      3/3

  ▄ ▄ ▄
  ██▀▀▀▀██
  █▄▀  ▀▄█     bento is awake
  ▀██▄▄██▀     opencode · deepseek-v4.1-flash · fallback claude

  opening the team chat...
```

- one hop, the crown appears, the state badge changes from `starting` to `capataz`;
- the screen holds for **<= 800 ms** and transitions to the chat with no fade and no spinner longer than the transition itself;
- with reduced motion the crown and the badge are already in place and the line is fully typed.

### 11.6 your team

The third step is the normal conversation surface, not a form: an inline timeline, a card for the suggestion and the anchored composer.

```text
┌─ bento ─────────────────────── workspace sheeps · team home · 0 sheep ─┐
│ bento: let's configure your team.                                      │
│        what are you building here? one line is enough.                 │
│                                                                        │
│ ┌ suggestion ────────────────────────────────────────────────────────┐ │
│ │ workspace  sheeps                                                  │ │
│ │ channels   #sheeps   #reviews                                      │ │
│ │   scout     repo-scout   read    #sheeps                           │ │
│ │   reviewer  reviewer     read    #reviews                          │ │
│ │   fixer     fixer        write   #reviews                          │ │
│ │ [a] create  [e] adjust  [d] start over  [enter] details            │ │
│ └────────────────────────────────────────────────────────────────────┘ │
│ > _                                                                    │
└────────────────────────────────────────────────────────────────────────┘
  enter send · shift+enter newline · / commands · esc defer · c chat
```

- the suggestion card is the only card on screen and every line inside it is a click target: clicking a sheep opens its brain/channel editor;
- `[a]`, `[e]` and `[d]` are buttons with hover state and an equivalent key;
- the bots-talking question is a two-option row (`[enter] no` · `y yes`), never a free-text field;
- the composer keeps the same behavior as the panel composer: `enter` sends, `shift+enter` breaks the line, `/` opens commands, `esc` defers;
- after `setup_done`, the panel replaces the onboarding screen and opens on the `bento` tab.

### 11.7 states

| state | what the screen shows | motion |
|---|---|---|
| `starting` | empty frame with header | none |
| `arriving` | bento entering, then hopping | walk + one hop |
| `welcome` | bubble `let's configure sheeps` + actions | bubble typing |
| `cli_select` | authenticated CLI list | none |
| `brain` | four model tiers | none |
| `activating` | bento with crown, activation line | one hop |
| `team_chat` | conversation + composer | caret only |
| `proposal` | conversation + suggestion card | none |
| `adjusting` | conversation + composer focused | caret only |
| `confirming` | conversation + p1 card | none |
| `creating` | progress line replacing the card | spinner in the sheep's eyes |
| `setup_done` | summary line, then the panel | none |
| `blocked` | persistent problem line + list | none |
| `waiting_input` | one line + exact command | none |
| `degraded` | persistent warning line + screen | none |
| `failed` | error line + the kept draft | none |
| `deferred` | resume line | none |

`blocked`, `waiting_input`, `degraded`, `failed` and gates are **never animated** and never use the sheep's expression as the only signal.

### 11.8 mouse and keyboard

| action | mouse | keyboard |
|---|---|---|
| start | click `enter start` | `enter` |
| select a CLI | click the row | `↑`/`↓`, `j`/`k` |
| confirm a CLI | double click the row | `enter` |
| rescan CLIs | click `r rescan` | `r` |
| explain evidence | click `?` | `?` |
| pick a model | click the value | `1..3`, `enter` in the picker |
| choose fallback | click the row | `4` |
| accept the brain plan | click `enter accept` | `enter` |
| send a message | click the composer, then `enter` | `enter` |
| newline | - | `shift+enter` |
| open a sheep editor | click the sheep line | `tab` to the line, `enter` |
| create | click `[a] create` | `a` |
| adjust | click `[e] adjust` | `e` |
| start over | click `[d] start over` | `d` |
| defer | click `esc later` | `esc` |
| scroll a long list | wheel | `pgup`/`pgdn` |

Every clickable target has a stable hit area recomputed on resize; hover and focus are distinguished by both border style and color; no action requires memorized coordinates.

### 11.9 motion rules

- motion exists to explain **arrival, activation and progress**, nothing else;
- one animation at a time, one hop per screen, total animated time per step **<= 1.2 s**;
- frame cadence around **120 ms** for the walk and **180 ms** for the hop, matching the reference cycle;
- animation pauses when the terminal loses focus and does not restart on refocus;
- `NO_MOTION=1`, `--no-motion` or reduced motion render the final frame directly;
- no blinking, no marquee, no looping idle animation;
- the caret in the composer is the only continuous motion during the chat.

### 11.10 copy rules

- every visible string is **lowercase**, including the first character: headings, questions, buttons, states, hints and names;
- punctuation is minimal: no terminal period on one-line questions, no exclamation marks;
- no uppercase brand: `sheeps`, not `Sheeps`;
- literal strings that must not change:

| screen | string |
|---|---|
| welcome | `let's configure sheeps` |
| cli | `which cli do you use most? it will be my brain` |
| brain | `opencode is my brain. pick a model for each size of task.` |
| brain rows | `simple`, `medium`, `complex`, `fallback` |
| activation | `bento is awake` |
| chat | `let's configure your team` |
| project | `what are you building here? one line is enough.` |
| suggestion | `here's what i'd set up` |
| adjust | `what should i change? name a workspace, channel or sheep.` |
| bots | `can bots talk to each other?` |
| per sheep | `which cli should \`<sheep>\` use?` / `which channel should \`<sheep>\` post in?` |
| confirmation | `create <n> sheep, <n> channels and workspace <name>?` |

- ids, commands, model names, paths and third-party output keep their original case.

### 11.11 acceptance criteria

1. the first run never renders the panel: no sidebar, tabs, flock list, gate queue or activity before `setup_done`.
2. arrival completes in **<= 1.2 s** and is skipped when motion is reduced; the static frame is identical to the final animation frame.
3. the CLI list contains only authenticated CLIs; forcing an unauthenticated engine into the fixture leaves the list unchanged and surfaces it only behind `?`.
4. the brain screen always has four rows with concrete defaults, and `enter` alone persists all four values; a fallback CLI that cannot serve the same tiers is refused before it can be selected.
5. no object exists before the confirmation card; denying it leaves zero sheep, zero extra channels and no orphan pasture.
6. the suggestion card shows workspace, channels and sheep, and every item is editable by click and by keyboard without creating anything.
7. bots-talking defaults to `no`; `yes` is scoped to shared channels, max 2 hops and never applies to `#flock`.
8. the whole flow works at 80x24, with `NO_COLOR`, without ornamental unicode and without a mouse; the crown degrades to `^`.
9. mouse and keyboard reach every action; a scripted interaction test covers each row of 11.8.
10. resize during any onboarding state preserves selection, composer cursor and scroll position.
11. snapshot tests cover every state of 11.7 with and without motion.
12. a lowercase lint over the onboarding screen fails on any uppercase character in visible text, including the arrival bubble and every button label.
13. `esc` at any point preserves the resume point; the next `sheep` returns to the same state and prints the step number.
14. error, panic and `q` restore the cursor and the terminal, including during the animation.

## 12. research questions

1. How does OpenCode organize sidebar, detail, input and command palette?
2. How does Herdr present multiple agents, machines and attach?
3. Which mouse events does Crossterm deliver reliably?
4. How to implement hit-testing without coupling the UI to the domain?
5. How to keep clickable areas correct after resize and scroll?
6. How to distinguish click, double click and drag without shaking the selection?
7. What focus behavior applies when switching between panel and terminal?
8. How to reach every action by keyboard, including context menus?
9. How to represent many bots without losing visual identity?
10. How to test interaction without depending on a human terminal?

Questions 1–6 already have a preliminary answer in the [UX patterns](../research/tui-ux-patterns.md) and [technical interaction](../research/tui-interaction.md) studies: visual organization, states, mouse events, hit-testing, resize, scroll and double click. The remaining ones stay open for the detailed design phase.

## 13. criteria for a future implementation

- every visible action has a keyboard equivalent;
- every button has a stable click area and feedback;
- mouse navigation does not require memorized coordinates;
- resizing loses neither selection nor focus;
- scrolling never moves clickable elements incorrectly;
- `unknown` is never presented as success;
- sensitive actions ask for explicit confirmation;
- the terminal is restored on exit, including on error;
- rendering works without color and without ornamental unicode;
- snapshot and interaction tests cover the main flows.

## 14. animation reference

The owner provided a Python example of an animated flock. It serves as a movement reference, not as project code.

### observed pattern

- full-screen dark background;
- cursor hidden during the animation;
- each sheep's label fixed;
- sprite rises one line in a wave pattern;
- phase offset per sheep;
- cadence of **180 ms** per frame;
- final cleanup with a visible cursor, reset and cleared screen.

### color correction

In the new version, the central face area uses **skin** as background color. It is no longer necessary to paint cheeks with `blush`:

```python
bg_skin = '\x1b[48;2;232;186;168m'
f"{wool}█▄{face}▀{bg_skin}  {face}▀{wool}▄█"
```

### good practices for a future TUI

- animate at most the working state or the selection;
- offer an option to turn movement off;
- respect the system's reduced-motion setting;
- cap the frame rate;
- pause animation when the window loses focus;
- never animate failures, approvals or critical states;
- labels and textual badges stay fixed and legible;
- use Ratatui's render cycle, not manual ANSI, in the final implementation;
- guarantee that `esc`, error and panic restore cursor and terminal.

### risks of the example

- it occupies more than 50 lines; it needs adaptation for 24x80 terminals;
- it redraws fixed areas manually;
- it does not handle resize;
- it has no fallback without color or without motion;
- it calls `python3` directly; future local examples must follow the project rule and use `uv`.

## 15. limit of this phase

This document is a **direction study**. It does not authorize code, prototype or release. The observed patterns and the technical feasibility will be consolidated into documentation before any implementation.
