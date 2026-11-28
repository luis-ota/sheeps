# Competitor research and positioning

**Cutoff date:** 24/11/2026  
**Method:** documentary research of official pages, documentation and public repositories. The facts below are claims published by the products themselves; no practical test, benchmark or independent validation was carried out. Inferences are identified.

## 1. Executive conclusion

- The market has already split into three models: **cloud workspace-chat** (`agentes.chat`, Grok Bot), **local agent apps** (OpenBot, MausBot) and **terminal runtimes** (Herdr).
- Four of the five products analyzed adopt **"use the AI you already pay for"**. Visible monetization has moved from tokens to **always-on execution, collaboration, governance and distribution**.
- On the published material, `agentes.chat` leads in **governance for non-technical teams**; Grok Bot in **autonomous experience integrated into existing work**; MausBot in **simple onboarding and an open-source app**; OpenBot in **flexibility of local executors**; Herdr in **terminal-native control, persistence and extensibility**.
- **Main inference:** the opportunity is not to build "another multiplexer" or "another bot chat". It is to build a **terminal-native, local-first, policy-first control plane**: several agents, explicit permissions, traceable cost, reproducible execution and proof of the work done.

## 2. Comparison matrix

| Product | Value proposition and audience | Distribution / execution | Autonomy and integrations | Onboarding | Visible monetization | Explorable gap — inference |
|---|---|---|---|---|---|---|
| **agentes.chat** [1] | Workspace similar to Slack/Teams, with people and agents in the same channels; multidisciplinary teams, no programming needed. | Always-on cloud; browser, desktop and phone as clients; free self-host. | Routines by schedule/event; multi-day missions in beta; 58 MCP shortcuts for 56 vendors; an agent has a role, an owner, a budget and access levels. | Creates a workspace, picks a plan/model and creates an agent by role; a host agent guides the first steps. | **US$29 / US$49 / US$99 per month**, depending on the workspace; annual billing lowers it to US$24/40/82. AI always extra. Product in open beta. | Strong on governance, but tied to the chat/cloud surface; the agent's computer is still in beta. A terminal can offer the same control without replacing the developer's workflow. |
| **OpenBot** [2] | Local-first desktop workspace of "persistent colleagues"; technical users, teams and agencies. | macOS, Windows, Linux; mobile apps; VPS/Docker self-host; optional managed server. | Multiple CLIs/ACP, local queues, channels, file transfer, browser and Computer Use; workflows with approval steps. | Install the app; onboarding can download the provider CLI; agent creation by prompt. | Free for personal/non-commercial use. Annual licenses shown: **EUR 7.20** for 1 member and **EUR 18** for 2 + EUR 10.80 per additional member. Servers: **EUR 24/40/80 per month, billed annually**. Free licenses until 01/12/2026. AI extra. | The README warns of full access without per-action confirmation after the initial consent. The license is source-available/non-commercial, not OSI open source. Room for a truly open and secure-by-default alternative. |
| **MausBot** [3] | Open chat for a personal or corporate "team of bots"; everyday work, not only code. | Local desktop; server on `127.0.0.1`; phone as companion; optional always-on Cloud. | Many CLIs; Composio for apps; automations by phrase, schedule, webhook and events; voice; bots delegate work to each other. Command/file approval is configurable. | Explicit four-step flow: install, connect a provider, create a bot, send a small task. | App **free, Apache 2.0**; Cloud **US$15/49/99**; Team **US$40 for 2 + US$20 per person**; Business self-hosted **US$299/month**. AI extra. The `enterprise/` folder has its own license. | New bots start with full access; integrations and the cloud create external dependencies. A terminal can deliver collaboration and memory without replicating a messaging app. |
| **Grok Bot** [4] | Managed "AI colleague" that runs end-to-end work; professionals, teams and knowledge work. | Persistent cloud computer per account; desktop, iOS, Android, Slack, Teams, Meet and Zoom; no self-host. | Proactive initiative, routines, memory, workflow demonstrations, delegation between bots and meeting participation. The model is chosen by the vendor. | Download, login, creation via instructions or voice; the official guide reports setup in **10–15 minutes**. | Included in **US$30 / US$100 / US$200**; weekly pool shared with other products, with overage charged. Teams from **US$30/seat/month**; Enterprise by contract. | No model choice or self-host; bots share files, sessions and logins on the same computer — they are not a security boundary. The pool is not published in absolute units. |
| **Herdr / herdr-core** [5] | Minimalist runtime for code agents: persistent terminals, multiple machines and agents that coordinate other agents. | Core local or accessed via SSH; TUI and app are clients; mobile connects to machines; no account. | Any terminal program; status via **OSC 7501**; `run`, `send`, `wait`, `read`, `attach`; OpenRPC API; versionable layouts/mods. The app and TUI are separate programs. | One-line install; `hc --skill`; the agent reads `AGENTS.md` and can modify layouts/mods. | **Free, Apache 2.0**; no paid plan published on the pages consulted. The runtime commits to remaining free. | The Core explicitly states that it is **not a sandbox or a permission broker**. The security, audit and business-orchestration layer can sit above it. |

## 3. Reading by dimension

### Value proposition and audience

- **`agentes.chat` and Grok Bot** sell a coworker, not a tool for programmers. The difference: `agentes.chat` emphasizes organizational memory, a human owner and a per-agent budget; Grok Bot emphasizes initiative, its own computer and 24/7 execution. [1][4]
- **OpenBot and MausBot** try to democratize the agent team without creating another AI model. OpenBot is more technical and multi-provider; MausBot prioritizes an accessible chat interface, voice and everyday automations. [2][3]
- **Herdr** avoids creating another agent: it owns the terminals and provides primitives so that existing agents work better. [5]

### Onboarding and autonomy

- The most explicit onboarding is **MausBot's**, because it starts with a small, useful task. Grok Bot also communicates a short setup time. [3][4]
- **Herdr** has good onboarding for users and agents who already live in the terminal, but it requires familiarity with CLIs, SSH and local permissions.
- There is a central tension between autonomy and security:
  - `agentes.chat`: approval for merge, deploy, rollback and sensitive actions;
  - Grok Bot: "Ask first" rules and Auto Review, but execution in a shared environment;
  - OpenBot and MausBot: full access available/configurable;
  - Herdr Core: no permission mediation; a "blocked" state is not an access barrier. [1]–[5]

### Integrations

- `agentes.chat`: MCP and business connectors, scoped per agent. [1]
- OpenBot: adapters for CLIs/ACP, browser and computer control. [2]
- MausBot: Composio for hundreds of apps, plus webhooks and events. [3]
- Grok Bot: connectors, Vault, sites and MCP/skills; the vendor chooses the model. [4]
- Herdr: integrates through the terminal, SSH and an open protocol; it does not concentrate SaaS connectors. [5]

### Pricing

**Fact:** the visible models are:

1. **Workspace/self-hosted:** `agentes.chat`.
2. **Commercial license + server:** OpenBot.
3. **Free app + optional cloud:** MausBot.
4. **Subscription with included usage:** Grok Bot.
5. **Free runtime:** Herdr.

**Inference:** competing on infrastructure price or reselling AI usage is fragile. The alternative product should charge for **control, trust, collaboration and predictable operation**, keeping the customer's AI and executors.

## 4. Gaps a terminal product can explore

### A. Executable governance, not just instructions

Herdr Core is not a permission broker; OpenBot and MausBot allow full access; `agentes.chat` solves governance, but inside a cloud chat workspace. [1]–[3][5]

**Opportunity:** terminal approvals bound to the exact **command, diff, file or transaction**, with:

- allow/deny per repository, branch, tool and environment;
- sandbox for risky actions;
- a local, exportable audit trail;
- rules versioned in the repository.

### B. Reproducible missions, not just persistent conversations

Everyone has some kind of routine or workflow. I did not find, in the pages reviewed, a terminal-native proposal centered on **a mission DAG with dependencies, retries, idempotency, checkpoints and replay**. This is a documentary gap, not proof of absence.

**Opportunity:** turn a task into an auditable execution: input → steps → artifacts → human decisions → final result.

### C. Memory and policy "as code"

`agentes.chat` offers a wiki and company memory; Herdr keeps layouts and settings in simple files. [1][5]

**Opportunity:** team memory scoped per repository, decisions reviewable via PR, and portability across machines, models and agents — without a mandatory proprietary database.

### D. Observability and cost per execution

`agentes.chat` controls API budget per agent; Grok Bot uses a shared pool and does not show the underlying model per request. [1][4]

**Opportunity:** a terminal-native ledger with cost, tokens, tools, duration and result per project/mission; alerts before overrun; JSON export for CI and analysis.

### E. Collaboration without another chat app

OpenBot, MausBot and `agentes.chat` already collaborate, but through channels and graphical interfaces. [1]–[3]

**Opportunity:** a shared task queue, ownership, asynchronous handoff and terminal notifications, integrated with Git, issues and PRs — without requiring the team to move to another chat.

### F. Safe onboarding by default

**Opportunity:** a command that detects the repository, CLIs and `hc`, proposes a minimal permission profile, runs a dry-run and only then releases the first mission. The differentiator would be starting with useful autonomy **without starting with full access**.

## 5. Recommended positioning

### Position

> **Terminal control plane for engineering teams: run several agents, limit what they can do, and have proof of what was done — without switching models or adopting another chat.**

### Initial audience

Developers and small teams who already run **two or more code agents**, across several repositories or machines, especially those who miss:

- permission control;
- traceability of decisions;
- reliable resumption;
- cost visibility;
- reproducible automation.

### Recommended MVP scope

1. **Adaptable runtime:** use or interoperate with `hc`, CLIs and ACP, without owning any model.
2. **Policy engine:** explicit permissions and approvals per action.
3. **Missions:** steps, dependencies, retries and artifacts.
4. **Audit and cost:** structured log per execution.
5. **Repository memory:** versionable, portable files.

### Suggested monetization — inference

- **Free:** individual use, local, one user.
- **Paid:** shared memory and policies, RBAC/SSO, central audit, managed execution and support.
- **Do not charge for or resell AI:** keep the customer's plans and keys.

### What to avoid

- A multiplexer clone competing only with Herdr.
- A chat clone competing with four established products.
- A generic bot marketplace.
- Fragile visual automation as the main differentiator.
- Promising "fully secure" while running shell with broad privileges.

## 6. Risks

1. **Fast commoditization:** Herdr already offers an open and strong runtime; OpenBot and MausBot already cover local collaboration; Grok Bot can package equivalent capability into a subscription. [2]–[5]
2. **Security:** shell is a high-impact surface. Herdr Core documents that it does not isolate agents; MausBot and OpenBot admit full access. One incident can destroy trust. [2][3][5]
3. **Licensing:** OpenBot is source-available under PolyForm Noncommercial; its commercial license forbids using it to build a competing product and requires consent for embedding. Do not derive code from it without legal review. [2]
4. **Dependence on providers:** usage rules for subscriptions, connectors and models may change. `agentes.chat`, for example, documents restrictions on provider plans. [1][2]
5. **Trust in status:** in the Core, status comes from the program via OSC 7501; programs without support provide no state. Automation must not treat "idle" as authorization to approve. [5]
6. **Recovery:** persistence when the client closes is different from resuming work after a machine restart. Herdr's documentation distinguishes layout restoration, native session and experimental handoff. [5]
7. **Privacy:** local-first reduces transport, but prompts, connectors and providers still receive data; the Herdr Core state is not encrypted by the core. [5]
8. **Adoption:** the terminal is excellent for the initial audience, but limited for non-technical buyers. Enterprise expansion will require a complementary interface, not just a TUI.
9. **Evidence:** this report is based on public documentation. Beta features, "coming soon" items, prices and limits may change; real performance and ROI need a pilot.

## 7. Sources

All accessed on **24/11/2026**, unless otherwise indicated.

### [1] agentes.chat

- https://agentes.chat/pt — product and plans.
- https://agentes.chat/pt/sobre — updated on 14/11/2026.
- https://agentes.chat/pt/docs/workspace-computer — updated on 14/11/2026.
- https://agentes.chat/pt/atualizacoes — publications dated 24/11/2026.

### [2] OpenBot

- https://openbot.run/pt — product, features and distribution.
- https://openbot.run/pt/pricing — annual prices shown in EUR.
- https://openbot.run/commercial-license — updated on 29/10/2026.
- https://github.com/nightly-labs/openbot — README, executors, architecture and permissions warning.
- https://openbot.run/guides/ai-agent-workflow — guide dated 12/11/2026.

### [3] MausBot

- https://mausbot.com/ — product, onboarding and local architecture.
- https://mausbot.com/pricing — individual, Team and Business plans.
- https://mausbot.com/guides/open-source-ai-agent-team — checked on 08/11/2026.
- https://mausbot.com/blog/meet-mausbot — updated on 15/11/2026.

### [4] Grok Bot

- https://x.ai/bot — proposal, features and prices.
- https://x.ai/pricing — plans and usage pool.
- https://x.ai/bot/guides/grok-bot-101 — guide dated 11/09/2026.
- https://docs.x.ai/grok-bot/faq — model, permissions, data, platforms and billing.
- https://docs.x.ai/x-subscription/grok-bot — inclusion and shared pool.

### [5] Herdr

- https://herdr.dev/ — app, execution and agents.
- https://herdr.dev/core/ — runtime and commands.
- https://herdr.dev/download/ — installation and free use.
- https://herdr.dev/guide/ — onboarding via agent.
- https://github.com/herdrdev/herdr-core/blob/master/docs/security.md — sandbox, access and state limits.
- https://herdr.dev/blog/herdr-is-joining-y-combinator/ — 06/08/2026; commitment to an open runtime.
- https://herdr.dev/tui/docs/session-state/ — documentation for version 0.9.5; persistence and restoration.
