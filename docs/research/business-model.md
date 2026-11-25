# Sheeps — business model, monetization and go-to-market

**Date:** 2026-11-25
**Status:** unvalidated desk research. This document is **not** a plan, a decision, or a spec, and **nothing in it is implemented**. No product test, customer interview, paid pilot or legal due diligence was performed.
**Scope:** business model for a terminal-first control plane for agent teams, with an open-source core and a zero-cost start for the user.
**Reading rule:** **[F]** = fact stated by an identified primary or secondary source; **[I]** = inference, estimate or recommendation from this report. Prices and terms change; revalidate before deciding.

> **Validation status:** every number, price, conversion rate and market-size figure below comes from public sources or modeling, not from Sheeps' own data. Treat the commercial thesis as a hypothesis to be tested with real users and real money. No code, pricing page, billing flow, license file or hosted service exists yet.

---

## 0. Executive summary

**Main recommendation — in one sentence:**

> **Sheeps should be genuinely open source at the local level and charge at the organization boundary: shared policy, human approval, evidence retention, provisioning and operations — never per agent, never per token.**

The free product must be complete for a solo shepherd. The paid product begins when the flock stops belonging to one person: when two people need to approve, when three machines need the same fence, when someone outside asks "prove what the agent did".

**Three paid products, in this order:**

| Order | Product | Hypothetical price | What it sells | When to launch |
|---|---|---|---|---|
| 1 | **Sheeps Team** | US$ 12–15/seat/month, minimum 3 seats | Shared fence and policy, common approval queue, single trail across machines, cost ledger, SSO included, 90-day retention | F1 (3–6 months) |
| 2 | **Sheeps Cloud** | +US$ 29–39/organization or +US$ 0.30–0.40/sandbox-hour | Always-on coordinator and managed sandboxes; the user does not operate a VPS | F2 (6–12 months) |
| 3 | **Sheeps Enterprise** | US$ 20k–40k/year + seat | Self-hosted hub, SCIM, SIEM export, 1-year+ retention, SLA, DPA, security review | F3 (12–24 months) |

**Five conclusions behind the recommendation:**

1. **[F] Almost no direct competitor charges for the local "orchestrator" itself; when it does, it is a low commercial license (OpenBot, €10/seat), not the center of revenue.** OpenCode is MIT and sells inference; MausBot is Apache-2.0 and sells cloud; agentes.chat and Grok Bot sell workspace/cloud; Herdr is Apache-2.0 and has no paid plan yet. The money, when it exists, is in **always-on compute, team seats, governance and support**.
2. **[F] Reselling inference is the worst place in the value chain.** OpenCode reported two consecutive break-even weeks on Go in September 2026, sells Console "at cost" and only earns the card fee; Warp includes usage "at API prices", with no markup. It is a volume and purchasing-negotiation business, not a small-product business.
3. **[F] The governance pain is large and measurable.** In October 2026, 52% of 900 technology leaders reported an agent incident or near-incident in the past year; only 9.5% had a formally accountable person; only 51% of agents had enforced policy; and 12.5% could trace the full chain of an action. This is exactly Sheeps' space.
4. **[F] But today the buyer of that pain is security/GRC, not the developer.** The "AI policy and agent runtime enforcement" category raised US$ 1.9B across 92 deals through November 2026 and already has funded competitors (Zenity, Runlayer, WhiteMatter, Straiker). Sheeps should not try to be another "AI governance platform" sold to the CISO; it should be the layer the **engineering team** adopts bottom-up and that later passes the CISO review.
5. **[F] The biggest strategic risk is not price: it is Herdr.** Herdr raised a US$ 6M seed led by Bessemer on 2026-09-08, is in YC F26, had ~47k stars in November and declared it wants to connect the machines that currently run the runtime (specialized press reports a Herdr Cloud in waitlist, with no date). The control plane is the natural continuation of its roadmap. Sheeps must be complementary and replaceable, not a clone of the runtime.

**What not to do (and why):**

| Do not | Reason |
|---|---|
| Charge per sheep/agent | It punishes exactly the behavior the product wants to encourage (more agents), and the buyer compares it with "agent is free" in the runtime. |
| Resell tokens/models | ~0 margin, provider ToS risk, and it removes from the user the choice that is the differentiator. |
| Paywall SSO or the local audit log | "SSO tax" has a median of +150% over base price and generates rejection; CISA recommends SSO and logging at no extra cost. In Sheeps, SSO belongs to Team, never as an add-on. In a product whose brand is trust, that would be shooting itself in the foot. |
| Monetize telemetry | Opt-in typically reaches a few percent; any data sale destroys the local-first promise. |
| Marketplace with a take rate early | Herdr's marketplace is an automatic index, with no review and no payments; "it is a discovery layer, not an economy". |
| Promise "secure" because there is approval | herdr-core is neither a sandbox nor a permission broker; approval reduces error, it does not contain arbitrary shell. |

---

## 1. Method, scope and limits of the evidence

**What was done:** reading official pricing, license, terms and documentation pages of competitors; reading industry reports and market research from November 2026; comparison with open-source/devtools companies that have scaled; reading the repository's internal documents (`docs/research/competitors.md`, `docs/research/summary.md`, `docs/product/mvp.md`, `docs/architecture/target.md`, `docs/open-questions.md`).

**What was not done:** installing and testing competitors; willingness-to-pay interviews; real price testing; legal review of license or trademark; patent due diligence; verification of private numbers (ARR of private companies is a third-party estimate, not audited accounting).

**Three confidence warnings:**

1. Competitor prices change fast. Grok Bot changed plans at least four times between August and November 2026; Warp replaced credits with dollars in October; OpenBot changed its license from Apache-2.0 to PolyForm Noncommercial in version 0.1.11. **[F]**
2. ARR numbers for private companies (Supabase, n8n, Grafana) come from Sacra estimates or founder statements, not audits. **[F] about the source; [I] about the value.**
3. "State of the market" surveys are largely produced or sponsored by vendors in the same market. The incident numbers were used because they converge across independent surveys (VentureBeat, Salt, Agen), but market size is treated as directional. **[I]**

---

## 2. The market in November 2026

### 2.1 Competitive map

| Product | Surface | License / model | Public price | What it actually monetizes | Risk to Sheeps |
|---|---|---|---|---|---|
| **OpenCode** (Anomaly) | Terminal, desktop, IDE, SDK | MIT (client) | Free; Go US$ 10, Go Plus US$ 40, Go Teams US$ 20/seat (min. 2); Console at cost + card fee | **Inference** (subscription and gateway) | High: it is the "harness" many shepherds already use; it can add multi-session/governance |
| **Herdr / herdr-core** | Runtime + TUI + native app | Apache-2.0 | Free; no paid plan published on 2026-11-25 | **No published revenue**; plan to connect machines (Cloud reported by third parties) | **Very high**: it is Sheeps' foundation and the closest competitor to the control plane |
| **OpenBot** | Desktop app + server | PolyForm Noncommercial 1.0.0 + commercial license | Free for personal use; commercial license €10/month (1 seat) or €25/month (2 + €10.80/extra); server €24/40/80/month (annual) | **Commercial license per seat + hosting** | Medium: the license price anchors the value of a "seat" low |
| **MausBot** | Desktop app + cloud | Apache-2.0 (app) | Free; Cloud US$ 15/49/99; Team US$ 169 (5 people); Business US$ 599; Business self-hosted US$ 299 | **Always-on cloud + team seats** | Medium: shows that teams pay for convenience, not for "orchestration" |
| **agentes.chat** | Team chat (web/desktop/mobile) | Self-host free; paid cloud | US$ 29/49/99 per **workspace** + US$ 4/extra person (not per seat) | **Cloud workspace** | Low in the technical ICP; high if the buyer is non-technical |
| **Grok Bot** | App + cloud + Slack/Teams/Meet | Proprietary | Included in X Subscription: US$ 30/100/200; teams US$ 30/100/200 per seat | **Subscription with usage included** | Low in the terminal ICP; high in the customer's budget |
| **Warp** (terminal comparable) | Terminal + agents | AGPL-3.0 (client, since Apr/2026) | Free; Build US$ 20 (US$ 18 annual); Max US$ 200; Business US$ 50/seat (US$ 45 annual) with SAML SSO | **Agent usage + team seat** | Medium: it is the price benchmark for "terminal for agents" |
| **Devin / Factory / Amp** (agent comparables) | IDE/CLI/cloud | Proprietary | Devin US$ 20/200, Teams US$ 80 + US$ 40/seat; Factory US$ 20/100/200, Teams US$ 60 + US$ 40/seat; Amp US$ 20, teams at no extra cost | **Model usage + seat + enterprise** | Low: they are "the agent", not the control plane |

**Reading [I]:** the market has already separated three things Sheeps must keep separate:

1. **Runtime** — who holds the process and the terminal (Herdr, tmux, Warp).
2. **Agent** — who thinks and writes code (Claude Code, Codex, OpenCode, Pi).
3. **Control plane** — who decides what may happen, approves, records and proves (Sheeps).

Sheeps should not compete in the first two. The opportunity is the third, and it is the one that still has no terminal-native winner.

### 2.2 What each competitor reveals about willingness to pay

- **agentes.chat [F]:** charges per *workspace*, not per seat, and says explicitly "you pay for the place where agents work, never for the AI". The US$ 49 Team plan covers 10 people; the US$ 99 Business plan covers 25. This is an anchor showing that **small teams accept paying ~US$ 5–10/person/month for cloud governance**, but the product is chat, not terminal.
- **MausBot [F]:** the US$ 169 Team plan for 5 people equals ~US$ 34/person/month; the US$ 299 self-hosted Business plan for 20 people equals ~US$ 15/person/month. The difference between cloud and self-hosted is the compute cost, not the software's value.
- **OpenBot [F]:** the €10/seat/month commercial license is the market's lowest anchor for "use at work". The server starts at €24/month. That is: **orchestration software alone is worth little; the bill rises when a machine enters.**
- **Grok Bot [F]:** no free plan; the cheapest is US$ 30/month and usage comes from a weekly pool shared with Cursor and Grok. It is the "subscribe and forget" model, which works for knowledge work, not for those already paying Claude/Codex.
- **OpenCode [F, unaudited number]:** 300k Go subscribers were reported in August 2026 (co-founder's number); Go only broke even in two consecutive weeks in September. This shows that **even with 200k+ stars, selling inference is hard** and that the required scale is enormous.
- **Herdr [F]:** 25k stars and 340k downloads in four months, US$ 6M seed, and no paid plan. The value is in distribution and runtime; monetization is not defined yet. **It is the competitor that can turn the control plane into a free feature.**

### 2.3 The hole Sheeps can occupy

**[I]** The hole is not "another TUI", nor "another chat". It is:

> **Proof of work per run, with policy versioned in the repository, across runtimes and across machines.**

What exists today:

- Herdr provides a persistent terminal and status, but **is neither a permission broker nor a sandbox** and state is not encrypted by the core. **[F]**
- agentes.chat provides approval and budget, but inside a cloud chat workspace. **[F]**
- OpenBot and MausBot provide configurable full access and warn that the agent starts with broad access. **[F]**
- Grok Bot provides a shared computer per account and says bots are not a security boundary. **[F]**
- None of them, in the reviewed pages, offers a **portable run receipt, anchored to the commit, with policy and approvals verifiable offline**. **[F] (documentary absence) / [I] (opportunity)**

That receipt is the core asset of the business. It is free to circulate (like a CI badge) and it is what the paying buyer wants to retain, search and export.

---

## 3. Open-source monetization models: what works, with numbers

### 3.1 Model comparison

| Model | How it works | Examples | Evidence of outcome | Fit for Sheeps |
|---|---|---|---|---|
| **Open core** | Open core; proprietary company features | GitLab, Grafana, n8n (fair-code) | GitLab: US$ 955M FY26 revenue, US$ 1B ARR, 87.4% gross margin. Grafana: ~US$ 605M ARR (Sacra, Aug/2026). n8n: >US$ 100M ARR under a non-OSI license | High, but with reputational risk if the line is drawn badly |
| **Managed cloud** | Free software; paid hosting | Supabase, Plausible, Ghost, MausBot | Supabase: ~US$ 251M annualized in Oct/2026, 13M registered devs, 250k+ payers, ARPC ~US$ 700/year (~2.5% registered→paid conversion). Plausible: self-host generates ~US$ 300/month; cloud pays for everything | **High** — the most natural model for "always on" |
| **Governance / enterprise** | SSO, RBAC, audit, retention, SLA | GitLab EE, Langfuse Enterprise (US$ 2,499/month), Arthur AI (from US$ 19k/year), IBM watsonx.governance (from US$ 3,500/month) | The agent governance category raised US$ 1.9B in 2026; market estimated at US$ 0.79B in 2026 → US$ 10.09B by 2033 (43.9% CAGR, vendor research) | **High, but only after a mature product**; the buyer is different |
| **Support** | Free software; paid SLA and engineer | Red Hat, Aiven, Canonical | Entry support costs 15–20% of license value; professional 20–25%; enterprise 25–30%. Aiven: floors of US$ 500/2,500/10,000 per month. Canonical: US$ 1,775–3,400/server/year | Medium: good for enterprise, does not build product |
| **Marketplace** | Fee on plugins/extensions | VS Code, Herdr (no payments), Zapier | Herdr: 762 plugins/749 repos in Aug/2026, 1,000+ in Oct, **no review, no payment, no economy**. VS Code never had a relevant paid marketplace | **Low in the short term**; high security risk |
| **Opt-in telemetry** | Usage data for product/GTM | Scarf, projects with beacons | Opt-in typically "a few percent"; GDPR and local-first expectations; LF requires legal review | **Do not monetize**; use at most for product |
| **Dual license (AGPL + commercial)** | Strong copyleft + paid license | Element/Synapse, Qt, CryptPad | Works when the buyer cannot accept AGPL; requires CLA and copyright control | Low: AGPL drives enterprise away and does not fit "open core" |
| **FSL / BSL (source-available)** | Temporary competition restriction, then Apache/MIT | Sentry (FSL), HashiCorp (BSL), Liquibase (FSL) | Sentry: 10k+ self-hosted organizations, 100k cloud customers, US$ 100M ARR; FSL becomes Apache after 2 years | Medium: protects against a hosted clone, but **is not open source** and contradicts the brand |

### 3.2 What the numbers say about conversion

**[F]** Public free→paid benchmarks in open source:

- Median of **2%** conversion from open-source users to a commercial product (Culta, 2026, base of 200+ devtools).
- Range of **1–3%** for most open-source enterprise businesses; 0.3–1% for mass-market tools; 3%+ is exceptional.
- Elastic converted ~1% of its base and still built a multibillion-dollar business, through volume and expansion.
- Self-hosted→cloud is usually **<1%** (up to 2–3% in the best cases).
- 99% of the community never pays (Novu case, cited in OSS model research).

**[I] Implication for Sheeps:** revenue cannot be planned on top of stars or downloads. The real funnel is:

```
downloads → active installs → flocks with 2+ humans → teams with an approval pain → payers
```

With Herdr's 340k downloads as a category ceiling, and 10% active retention, Sheeps would have ~34k active installs. If 3% create a team account (shared workspace), ~1,000 accounts; if 10% of those become payers, ~100 teams. At US$ 120/month ARPA, ~US$ 144k ARR. That is a healthy business for one person; it is not a venture-capital company.

**Conclusion [I]:** Sheeps should be designed to be **profitable with dozens of teams and a few enterprise accounts**, not to chase "millions of users". If it wants VC scale, it needs the cloud + enterprise axis, and then the sales cost changes the game.

### 3.3 The licensing lesson that matters most

**[F]** A license change is a one-way door in trust:

- HashiCorp moved from MPL to BSL in 2023 and faced community backlash (OpenTofu).
- Elastic moved from Apache-2.0 to SSPL in 2021 and later to AGPL.
- OpenBot moved from Apache-2.0 to PolyForm Noncommercial in 0.1.11; the README and FAQ now say "open source" with a commercial-use caveat.
- Sentry could only move because it had a CLA and because FSL converts to Apache in two years; even so, it is explicitly "Fair Source, not OSI".

**[I] Rule for Sheeps:** choose the license before the first external contributor and treat the choice as a product promise. If the core is Apache-2.0, it stays Apache-2.0. Paid parts are born in a separate repository/service, never in an `ee/` directory that changes license later.

---

## 4. Willingness to pay: who pays, why and how much

### 4.1 Evidence of pain

| Source | Sample | Finding | Reading for Sheeps |
|---|---|---|---|
| VentureBeat Pulse (Oct/2026) | 102 orgs with 100+ employees | 46% had an agent incident or near-incident in 12 months; 39%→51% say they enforce runtime permissions | The pain is real, but many are still only "observing" |
| State of AI Agent Security (Oct/2026) | 900 technology leaders | 52% with an incident; 9.5% with a named owner; 51% of agents with enforced policy; 11.6% fully secure before go-live; 75% will increase agents | The gap between "having an agent" and "governing an agent" is the market |
| Salt Security (2026 H2) | 380+ professionals | 87% have at least 1 agent; 60% have more than 10; 12.5% trace the full chain; 17.5% can stop an agent automatically | "Proof of what happened" is scarce and valuable |
| Agen.co (Sep/2026) | 300 US CISOs/CSOs | 54% with an incident; 61% discovered it later; 53% use shared keys; 18% check identity on every action | Per-agent identity and per-action trail are purchase pains |
| IBM (Oct/2026) | 3,200 EMEA executives | 80% had an AI incident reach the board; only 37% have governance designed for agents | Executive sponsorship exists, but the budget is security/GRC |

**[I] What this means commercially:** the pain exists, but it is **episodic**. Nobody wakes up wanting "a control plane". The purchase happens when:

1. an agent did something wrong (push, deploy, delete, spend);
2. a customer/auditor asked for evidence;
3. the team grew and nobody knows who approved what anymore;
4. the token bill blew up and nobody knows which sheep caused it.

The product must be ready **at the moment of the incident**, and the upgrade trigger must be visible: "your flock has 3 machines, 2 approvers and no shared trail".

### 4.2 Segmentation and WTP range

| Segment | Size | Main pain | What it pays today | WTP [I] | Priority |
|---|---|---|---|---|---|
| **Solo shepherd** (senior dev, 2–5 agents) | Large | Losing context, babysitting agents, fear of leaving them running | Nothing beyond the model; maybe US$ 20 for Warp/OpenCode | US$ 0–10/month | Free product; not revenue |
| **Microteam tech lead** (3–10 devs) | Medium | Approval, independent review, cost | Warp Business US$ 45/seat; OpenBot €10; MausBot Team ~US$ 34/person | US$ 10–20/seat/month | **First payer** |
| **Platform/SRE** (10–50 devs, multiple machines) | Smaller | Cross-repo policy, audit, secrets, cost per mission | Observability (Langfuse US$ 29–199), CI, Vault | US$ 25–40/seat + platform | **Natural expansion** |
| **Regulated enterprise** (fintech, health, gov) | Smaller | Audit evidence, SSO, retention, isolation | GRC (Arthur US$ 19k+/year; IBM US$ 3.5k/month; Credo US$ 30–150k/year) | US$ 20k–100k/year | Phase 3, after SOC 2 |
| **Agency/consultancy** | Medium | Delivering agent work to clients with proof | Consulting hours; in-house tools | US$ 50–200/client/month | **Channel**, not only customer |

**Price anchors [F]:**

- Warp Business: **US$ 45–50/seat/month** (SAML SSO included).
- MausBot Team: **US$ 169/5 people** (~US$ 34/person).
- OpenBot commercial license: **€10/seat/month**.
- OpenCode Go Teams: **US$ 20/seat/month** (inference included).
- agentes.chat Team: **US$ 49/workspace** for 10 people (~US$ 5/person).
- Langfuse Pro: **US$ 199/month**; Enterprise **US$ 2,499/month** (audit logs, SCIM, SLA).
- Arthur AI: enterprise from **US$ 19k/year**.
- SSO tax: median **+150%** over base price across 34 vendors.

**[I] Reading:** Sheeps cannot cost more than Warp Business per seat, because it includes neither model nor terminal. It can cost more than OpenBot because it includes approval and audit across machines. The defensible range is **US$ 12–20/seat/month** for team and **US$ 25–35** for business, with a floor of 3–5 seats to avoid US$ 15 accounts that cost more in support than they pay.

### 4.3 What the customer does **not** pay for

- **Not for "another dashboard".** They already have Grafana, Datadog, Langfuse.
- **Not for "a better chat".** They already have Slack, agentes.chat, Grok.
- **Not for "a prettier terminal".** Warp is free at the basic level and Herdr is Apache.
- **Not for marked-up tokens.** They know the API price and compare.
- **Not for generic "security".** They pay for a concrete obligation: passing the review, answering the auditor, stopping the Friday deploy.

---

## 5. Costs and unit economics

### 5.1 Product cost structure

| Item | Cost [F/I] | Note |
|---|---|---|
| **Local software (free tier)** | ~US$ 0 marginal | Download, CI, binary signing, docs. It is the model's best CAC. |
| **Hosted coordinator (multi-tenant)** | US$ 1–5/organization/month [I] | One shared Postgres + workers; grows with runs, not downloads. |
| **Agent sandbox** | **US$ 0.1656/h** for 2 vCPU/4 GB (E2B and Daytona, list price in Nov/2026) [F] | 100 h/month = US$ 16.56; 730 h (always on) = US$ 120.89. Cheaper alternatives: Fly Sprites ~US$ 0.0385/CPU-h; Upstash Box US$ 0.10/busy vCPU. |
| **Receipt storage** | US$ 0.02–0.10/GB/month [I] | JSON + compressed diffs; retention is a pricing lever, not a cost. |
| **Support** | 1 person covers 50–150 small teams [I] | The real bottleneck. Each team generates 1–2 tickets/month in the first months. |
| **SOC 2 Type II** | low five figures/year (auditor + tooling) [I] | Required for enterprise; budget with the auditor before promising it. |
| **macOS/Windows signing** | Apple US$ 99/year; Windows EV US$ 200–400/year [I] | Without it, onboarding dies at Gatekeeper/SmartScreen. |
| **Legal** | US$ 3–10k in the first year [I] | License, trademark, DPA, terms, privacy. |

### 5.2 Margin per product

| Product | Price [I] | Variable cost [I] | Gross margin | Comment |
|---|---|---|---|---|
| Team (software) | US$ 12–15/seat | ~US$ 0.50/seat (coordination + storage) | **90%+** | The healthy business |
| Cloud (sandbox) | US$ 29–39/org with 100 h | US$ 16.56 compute + storage/egress | **43–58%** | Only closes with idle pause and small shape |
| Cloud (always-on 2vCPU/4GB) | US$ 120+/month | US$ 120.89 | **~0%** | **Do not sell always-on at MausBot's price**; MausBot's "always on" is automation, not a full-size box for 730 h |
| Enterprise (self-hosted) | US$ 20–40k/year | Support + legal + security review | **70–85%** | The best business, the slowest to sell |

**[I] Golden rule:** the free tier and Team have near-zero marginal cost. Cloud has a real cost and must be priced as compute, not as "software with cloud". If Cloud cannot reach 45%+ margin, it should be a partner (E2B/Daytona/Fly), not an owned product.

### 5.3 Break-even

Solo scenario, annualized costs [I]:

| Item | US$/year |
|---|---|
| Infra + domains + CI | 3,000 |
| Apple/Windows signing | 600 |
| Legal + accounting | 6,000 |
| Design/occasional contracts | 4,000 |
| **Total** | **~13,600** |

With US$ 120/month ARPA, operational break-even is **~10 paying teams**. That is achievable with design partners; it does not require venture capital. The founder's opportunity cost is the variable missing from the table.

---

## 6. Risks, licensing and governance

### 6.1 Risk matrix

| # | Risk | Prob. | Impact | Early signal | Mitigation |
|---|---|---|---|---|---|
| 1 | **Herdr launches a control plane/policy/cloud** and turns Sheeps into a feature | High | Critical | "Herdr Cloud" post with approvals/audit; PM hiring; published price | Be complementary and portable: thin adapter, work with tmux/CI, exportable receipt. Partnership conversation early. |
| 2 | **Provider ToS change** (Claude/ChatGPT) breaks "use your plan" | High | High | New OAuth/Agent SDK limit; harness blocking | Do not promise cloud subscription login; use API key or unmodified official CLI with the user's own login; detect and warn. |
| 3 | **Security incident** with an agent shell | Medium | Critical | CVE in plugin; HN report; sandbox escape | Sandbox by default for untrusted work; disclosure policy; least privilege; never promise "secure". |
| 4 | **Relicensing backlash** | Medium | High | HN thread; fork; drop in contributions | Apache-2.0 core forever; paid in a separate service/repo; DCO; controlled trademark. |
| 5 | **Commoditization** by OpenCode/Cursor/Warp adding policy | High | Medium | Native approvals feature; audit in their enterprise plan | Focus on portable, cross-runtime proof, not on TUI. |
| 6 | **Terminal TAM** and adoption by non-technical managers | High | Medium | Low team conversion; requests for web | Export/CLI/JSON first; read-only web later; do not become chat. |
| 7 | **Support load** in a small team | High | Medium | Tickets/100 installs rising; response time | Docs, templates, community, paid support only at Business+; realistic SLA. |
| 8 | **Enterprise cycle + SOC 2** | Medium | High | Deal stuck in security review | Only enter F3; use Vanta/Drata; contract the auditor; DPA and subprocessors ready. |
| 9 | **Brand collision** (Herdr uses a ram/🐑 in its identity) | Low | Medium | Confusion in search/events | Trademark search; distinct visual system; do not use "herdr" in the name; register "Sheeps". |
| 10 | **Dependency on herdr-core preview API** | Medium | Medium | Breaking change in JSON-RPC | Isolated `HerdrPort`; PTY/tmux fallback; contract tests; version pin. |

### 6.2 The Herdr risk in detail

**[F] Facts:**

- Herdr is Apache-2.0 and the founder promised to keep the runtime open; it moved from AGPL to Apache before YC.
- Raised a US$ 6M seed (Bessemer, YC, e2vc, Tobi Lütke, Dane Knecht) on 2026-09-08.
- The stated roadmap includes "bringing the machines that currently run Herdr closer"; secondary sources report a Herdr Cloud in waitlist, with no date.
- 762 plugins/749 repos in Aug/2026; the marketplace is an automatic index, with no review and no payments.
- The core **is neither a sandbox nor a permission broker**; state is not encrypted by the core.

**[I] Strategic reading:**

1. Herdr has distribution and capital; Sheeps has (potentially) the layer Herdr decided not to build.
2. If Herdr builds that layer, Sheeps loses most of its value. If Herdr does not, Sheeps can be the "official plugin" that gives policy and proof to the runtime — and that is a defensible position.
3. The most rational move early is **integrate deeply and stay portable**: `sheep` works with herdr-core, but also with tmux/SSH/CI. This reduces hostile-acquisition risk and increases the value of a partnership/acquisition.
4. Do not copy Herdr in runtime, TUI or marketplace. Copying Herdr is losing.

### 6.3 Licensing: options and recommendation

| Option | Core | Paid layer | Pros | Cons | Verdict |
|---|---|---|---|---|---|
| **A. Full Apache-2.0 + paid cloud/service** | Apache-2.0 | Hosted service, support, enterprise | Maximum trust; aligned with herdr-core; enterprise accepts; fork protects the user | Anyone can host it; must win on operations and brand | **Recommended** |
| **B. Open core (proprietary `ee/`)** | Apache-2.0 | Company features in the same repo | Known pattern; earlier revenue | "Open source with an asterisk"; backlash risk; SSO tax | Second option |
| **C. FSL on the server** | Apache-2.0 client; FSL hub | Hosting/commercial | Protects against cloning for 2 years; becomes Apache | **Not OSI**; contradicts the brand; compliance must review | Only if there is a real clone threat |
| **D. AGPL + dual** | AGPL-3.0 | Commercial license | Copyleft protects; revenue from those who cannot accept AGPL | Drives enterprise away; requires CLA; confuses the narrative | No |
| **E. BSL** | BSL | Commercial license | Broad protection | 4 years by default, many parameters, bad reputation | No |

**Recommendation [I]:**

- **Core, TUI, CLI, policy engine, local approval service and receipt format: Apache-2.0, forever.**
- **Hosted service (Sheeps Cloud) and enterprise connectors (SCIM/SIEM/multi-org consolidation): separate products.** If they are code, they live in a separate repository with their own license and a clear label; if they are a service, there is no code license to discuss.
- **Contributions: DCO, not CLA.** A CLA makes future relicensing easier but signals exactly the risk the community fears. If the founder wants legal optionality, the decision must be explicit and communicated on day 1.
- **Trademark:** register "Sheeps" and the visual system; the `sheep` binary name is generic and should not be the brand.
- **Never** put a local security function (fence, approval, audit export) behind payment. **SSO belongs to Team from the start, with no add-on.** What is paid for is **aggregation, retention, provisioning (SCIM), packaged evidence and SLA**.

**[I] Why this is consistent with the "zero-cost start" premise:** the free tier is not bait; it is the complete product for one person. Monetization begins in collaboration and operations, which are real costs and real pains. It is the same design as Supabase (free local, paid hosted), Grafana (OSS, enterprise/cloud) and Sentry (self-host FSL, paid cloud) — except that Sheeps can be more permissive than Sentry.

### 6.4 The tension between "all Apache" and team revenue

This is the hardest decision in the model and must be faced head-on.

If the CLI, the policy engine, the approval service **and the coordination hub** are all Apache-2.0, a team can run the entire Sheeps stack on its own server without paying anything. Team revenue then depends on **convenience** (not operating the hub), **support** and **managed retention** — not on a gated feature. Conversion tends to be lower (self-hosted→cloud benchmark <1–3%), but trust is maximal and the "genuinely open source" story is verifiable.

The three coherent paths:

| Path | What is open | What is paid | Expected conversion [I] | Reputation cost |
|---|---|---|---|---|
| **A1. All Apache + cloud/support** | Everything, including the hub | Hosting, support, enterprise | Low to medium (1–3%) | None |
| **A2. Apache core, open hub but "community self-host"** | CLI, engine, hub | Hosted Team + support; self-host of the hub without SLA | Medium (2–5%) | Low, if communicated |
| **B. Open core in the hub** | CLI, engine, protocol | Proprietary hub/SCIM/SIEM | High (5–10%) | High: "open source with an asterisk" |

**Recommendation [I]:** start with **A2**. The hub code is open (anyone can audit and run it), but paid Team is the hosted experience with SLA and support; self-hosting the hub is documented as "do it yourself, no SLA". This preserves the brand, allows writing "Apache-2.0" without fine print, and still gives the team a real reason to pay. If, after 6–12 months, most teams are self-hosting and revenue is not coming, reevaluate **B** as a new product — never as relicensing of what was already published.

The fatal mistake would be launching as "open source", gaining trust with that, and then, at the first revenue squeeze, closing the hub. That is exactly the script the market has already seen and that destroyed goodwill at HashiCorp, Elastic and OpenBot.

---

## 7. Go-to-market

### 7.1 ICP and message

**Initial ICP [I]:**

- Tech lead or senior dev on a team of 3–15 people.
- Runs **2+ coding agents** (Claude Code, Codex, OpenCode) in 2+ repositories or machines.
- Has already had a scare: an agent made an improper push, ran a destructive command, spent tokens without control, or delivered something nobody could reproduce.
- Values terminal, Git and versioned files; does not want to migrate to another chat.

**Message (one sentence):**

> "Your agents already work. Sheeps makes them work under your fence — and delivers a signed receipt for every mission."

**90-second proof (launch demo):**

1. Two sheep: `reviewer` and `fixer`.
2. `fixer` tries `git push`; the gate blocks it and shows the exact command, the diff and the policy.
3. The human approves; execution continues; the receipt is generated with diff, checks, cost, policy and hash.
4. The receipt is attached to the PR as a comment — and anyone can verify it offline.

That last step is the distribution engine. Whoever sees the receipt asks "what tool is this?".

### 7.2 Channels, in order of cost-effectiveness

| Channel | Cost | Why it works | Metric |
|---|---|---|---|
| **Show HN + Lobsters** | 0 | Exact audience; Herdr got 25k stars in 4 months there | Installs in the week; comment quality |
| **Plugin published on Herdr/OpenCode** | 0 | Borrows distribution from an ecosystem of 700+ plugins | Installs via plugin; retention |
| **asciinema/YouTube 90 s** | 0 | Terminal is visual; the "push block" is memorable | Views → install |
| **r/ClaudeAI, r/codex, r/ExperiencedDevs** | 0 | Specific pains of people already running 3+ agents | Qualitative conversations |
| **Design partners (5–10)** | Time | Feedback and real use case; first payer | 3 cases with numbers |
| **OSS-qualified leads (Scarf/opt-in)** | Low | Identifies companies with 5+ installs without PII | Accounts with 5+ machines |
| **Agencies/consultancies** | 15–20% referral | They implement agents for clients and need proof | Enterprise pipeline |
| **Compliance content** | Time | "What an auditor will ask about agents" attracts the right buyer | Whitepaper downloads |

**What not to do early [I]:** paid ads, conference booth, SDR, generic webinar, hyperscaler partnership, paid marketplace. CAC does not work before there is proof of retention.

### 7.3 Funnel and math

Illustrative model [I], with explicit assumptions:

| Stage | Assumption | Result |
|---|---|---|
| Downloads/installs | 10% of Herdr's 340k downloads in 12 months | 34,000 |
| Activation (1 completed mission) | 25% | 8,500 |
| Flock with 2+ humans | 10% | 850 |
| Account that tries Team | 30% | 255 |
| Conversion to paid | 25% | ~64 teams |
| ARPA | US$ 120/month | **US$ 7,680 MRR / ~US$ 92k ARR** |

This is the "good, solo" scenario. To exceed US$ 500k ARR, it needs **enterprise** or **cloud at volume** — and then the team and CAC change.

### 7.4 Partnerships and ecosystem

- **Herdr:** official policy/receipt plugin; do not compete on runtime. If Herdr launches Cloud, Sheeps can be its "audit layer".
- **OpenCode:** plugin/skill that runs `sheep` inside the harness; leverage the base of 22M devs/month (vendor number).
- **Sandbox providers (E2B, Daytona, Fly):** compute partnership instead of building infra.
- **Agencies:** partner program with referral and audit material; agentes.chat already signals this channel with a Partner Program.
- **Compliance community:** audit firms and SOC 2 consultancies as a referral channel for enterprise.

---

## 8. Pricing hypotheses

### 8.1 Recommended structure

| Plan | Price [I] | Seats | Includes | Does not include | Value metric |
|---|---|---|---|---|---|
| **Free** | US$ 0 | 1 | Unlimited flock, 1 machine, fence, gate, receipt, JSON export, 7-day retention | Long retention, multi-org, SCIM | Install |
| **Team** | US$ 12–15/seat/month (annual), min. 3 | 3+ | Shared policy, common queue, 5 machines, cost ledger, SSO, 90-day retention, email support | SCIM, SIEM, SLA | **Person who approves** |
| **Business** | US$ 25–35/seat/month, min. 5 | 5+ | SCIM, 1-year retention, SIEM export, RBAC, multi-pasture, priority support | Self-hosted, 99.9 SLA | **Person + machine** |
| **Enterprise** | US$ 20–40k/year + seat | Unlimited | Self-hosted hub, air-gap, custom retention, DPA, security review, SLA, named engineer | — | **Governed organization** |
| **Cloud add-on** | US$ 29–39/org (100 h) or US$ 0.30–0.40/h | — | Managed coordinator and sandbox, idle pause | Tokens/model | **Sandbox hour** |

**Why seat and not agent [I]:**

- Value is born when **a human needs to approve or answer for another**. Charging per agent punishes usage and encourages "hiding" sheep.
- The buyer understands seats (they already pay Warp, GitHub, Slack).
- Enterprise governance is already sold per seat or per organization; the exception is a vendor that charges per agent (Rends: US$ 1,500/month for 3 agents; US$ 7,500/month for 10), but that is a regulated-risk market with a different budget.

**Note on SSO [I]:** SSO is a product feature, not an add-on. In the hosted plan, it belongs to Team; in self-host, it comes with the hub. What is paid for in Team is hosted operation, support and managed retention — not the ability to log in with the company IdP.

**Why not charge per run [I]:** the customer cannot predict volume; the bill becomes a tax on autonomy. If usage pricing is needed, charge for **sandbox hours** (real, visible cost), not for logical runs.

### 8.2 Anchoring

| Reference | Price | What Sheeps learns |
|---|---|---|
| Warp Business | US$ 45–50/seat | Ceiling for "terminal with a team"; Sheeps should stay below |
| MausBot Team | ~US$ 34/person | Small teams pay for cloud convenience |
| OpenBot license | €10/seat | Floor for "use at work" |
| OpenCode Go Teams | US$ 20/seat | Price with inference included; without inference, Sheeps can charge less |
| agentes.chat Team | US$ 49/workspace (10 people) | Workspace is cheaper than seat; competes with non-technical buyers |
| Langfuse Pro/Enterprise | US$ 199 / US$ 2,499/month | Observability enterprise starts at ~US$ 30k/year |
| Arthur AI / IBM / Credo | US$ 19k/year / US$ 3.5k/month / US$ 30–150k/year | Enterprise governance is five to six figures |

### 8.3 Experiments to validate (in this order)

1. **Price fake door** before building Team: a page with 3 plans, a "join the Team waitlist" button; measure clicks, not purchases. **[I]**
2. **10–15 Van Westendorp interviews** with the ICP: too expensive/too cheap, acceptable, bargain. Segment by "already had an incident" vs "did not". **[I]**
3. **Paid pilot** of 6 weeks for US$ 500–1,500 with 3–5 teams; conversion to annual is the signal, not stated satisfaction. **[I]**
4. **Price A/B** in self-serve: US$ 10 vs US$ 15 per seat, minimum 3; measure conversion and churn, not just revenue. **[I]**
5. **Instrument the trigger:** when the team creates the 2nd machine, the 2nd approver or the 1st incident, show the contextual upgrade. Measure conversion per trigger. **[I]**

### 8.4 Anti-patterns to avoid

- **Charging for a "viewer seat"**: the auditor must see for free; charge those who approve/operate.
- **Using retention as a hostage**: having 7/90/365 days is normal segmentation; the mistake is selling "don't lose your history" as a threat and not letting the customer export everything on day 1.
- **Pricing per "mission"**: the customer does not know how many missions it will have; it becomes fear of using the product.
- **Aggressive annual discount early**: 2 months free is standard; 50% destroys the anchor.
- **An "unlimited" plan without a machine limit**: an agency connects 50 clients and support cost explodes.

---

## 9. Phased roadmap

### F0 — Trust and proof (0–3 months, all free)

**Goal:** prove that Sheeps is safe enough to run in someone's repository.

- Apache-2.0, DCO, `SECURITY.md`, public threat model, disclosure policy.
- Local MVP: 1 validated provider, flock, pasture, fence, gate, receipt, `--json`.
- Zero telemetry by default; local `sheep doctor` and `sheep stats`.
- Official plugin for Herdr (and, if cheap, OpenCode).
- 3–5 design partners; 10 recorded demos; one technical post every two weeks.

**Gate to F1:** 50 external weekly active flocks; 20 receipts/week generated by third parties; no P0 security issue; 3 design partners willing to pay for something.

### F1 — Team (3–6 months)

**Goal:** first recurring revenue with minimal infrastructure.

- Policy in a versioned file in the repo + `sheep policy diff` on the PR.
- Shared approval queue (2+ humans), multi-machine, cost ledger, SSO.
- 90-day retention; JSON/CSV export; public receipt link (read-only, with expiration).
- Stripe, 30-day trial without a card, Team plan US$ 12–15/seat (min. 3).
- Docs on "how to pass the security review" and "what an auditor asks".

**Gate to F2:** 10 paying teams; ~US$ 1.2k MRR; monthly churn <5%; 2 cases with numbers; support <2 tickets/team/month.

### F2 — Cloud and Business (6–12 months)

**Goal:** remove VPS operations from the path and sell to platform/SRE.

- Optional Cloud: hosted coordinator + sandbox via partner (E2B/Daytona/Fly); idle pause; hourly or package pricing.
- SSO already available since F1; now SCIM, RBAC, 1-year retention and SIEM export.
- Business US$ 25–35/seat; cloud add-on US$ 29–39/org.
- Status page, DPA, subprocessors, retention policy.

**Gate to F3:** 30% of Team customers adopt cloud; cloud gross margin ≥45%; zero provider ToS incident; 3 Business customers.

### F3 — Enterprise (12–24 months)

**Goal:** annual contract, self-hosted and auditable evidence.

- Self-hosted hub (Docker/Helm), air-gap, custom retention, receipt anchoring in S3 Object Lock/git.
- SOC 2 Type II; ISO 27001 if there is European demand; DPA and security questionnaire ready.
- 99.9% SLA, 24×5 or 24×7 support, named engineer, architecture review.
- Partner program (agencies, compliance consultancies) with referral.
- Price: US$ 20–40k/year + seat; support 15–20% of ACV.

**Sustainability gate:** 3 enterprise customers renewing; 90% net retention; CAC payback <18 months; total gross margin >75%.

### Kill/pivot criteria

| Signal | When | Action |
|---|---|---|
| <10 paying teams after 6 months of Team | F1+6 | Rethink the team thesis; test cloud-only or support-only |
| Herdr launches native, free policy + audit | Any phase | Pivot to cross-runtime evidence/attestation or seek partnership/acquisition |
| Cloud margin <35% after 3 months | F2 | Stop owning cloud; become a compute partner |
| No design partner accepts paying for a pilot | F0+3 | The product solves a small pain; go back to the problem, not to the price |
| Security incident rate rises | Any phase | Freeze features, fix isolation, public disclosure |

---

## 10. Financial scenarios

Assumptions: Team ARPA of US$ 120/month; Enterprise US$ 25k/year; cloud at 50% margin; costs growing with support. **[I]**

| Scenario | Year 1 | Year 2 | Year 3 | Team | Note |
|---|---|---|---|---|---|
| **Bootstrap** | 15 teams → US$ 1.8k MRR | 60 teams + 1 enterprise → ~US$ 110k ARR | 140 teams + 3 enterprise → ~US$ 275k ARR | 1–2 | Sustainable, no VC; stagnation risk |
| **Base** | 30 teams → US$ 3.6k MRR | 150 teams + 3 enterprise → ~US$ 290k ARR | 400 teams + 8 enterprise → ~US$ 820k ARR | 3–4 | Requires consistent GTM and SOC 2 in year 2 |
| **Venture-lite** | 60 teams → US$ 7.2k MRR | 400 teams + 10 enterprise → ~US$ 830k ARR | 1,200 teams + 25 enterprise → ~US$ 2.4M ARR | 8–10 | US$ 2–3M seed; competes with Herdr for talent and attention |

**Reading [I]:** the bootstrap scenario is the most likely and the most aligned with the "no cost to the user" premise. The venture scenario only makes sense if Cloud becomes a real product and if enterprise accepts a small vendor — which normally requires SOC 2, references and insurance.

---

## 11. Decisions that need to be made

| # | Decision | Options | Recommendation | Deadline |
|---|---|---|---|---|
| 1 | Core license | Apache-2.0 / FSL / AGPL+dual | **Apache-2.0 forever** | Before the 1st contributor |
| 2 | Hub/enterprise license | Apache / FSL / proprietary | **Apache-2.0 hub (A2)**; paid is hosting + support + SLA; reevaluate B only in F2 | F1 |
| 3 | CLA vs DCO | CLA / DCO | **DCO** (less friction, more trust) | F0 |
| 4 | Pricing metric | seat / machine / agent / run | **Seat + machine; never agent** | F1 |
| 5 | Cloud | build / partner | **Partner** (E2B/Daytona/Fly) until 45%+ margin | F2 |
| 6 | Enterprise | SaaS-only / self-hosted | **Self-hosted in F3**, with a lightweight hub | F3 |
| 7 | Telemetry | none / opt-in / opt-out | **None by default; explicit opt-in** | F0 |
| 8 | Brand | "Sheeps" / another | **Sheeps**, with trademark search and a visual distinct from Herdr | F0 |
| 9 | Support | community / email / SLA | **Community on free; email on Team; SLA on Enterprise** | F1/F3 |
| 10 | SSO | add-on / included | **Included in Team**, never an add-on; SCIM is what is paid for | F1 |
| 11 | Legal entity | BR / US / EU | Depends on the buyer; the US makes enterprise and DPA easier | F2 |

---

## 12. Facts vs inferences — quick index

| Claim | Type | Source |
|---|---|---|
| agentes.chat charges US$ 29/49/99 per workspace and is free self-hosted | F | [1] |
| OpenBot is PolyForm Noncommercial with a €10/seat commercial license | F | [2][3] |
| MausBot is Apache-2.0 and charges US$ 15/49/99 for cloud and US$ 169 for 5 people | F | [4][5] |
| Grok Bot only exists from the US$ 30 Premium and has no self-host | F | [6][7] |
| Herdr is Apache-2.0, free, with a US$ 6M seed; it plans to connect machines, and Herdr Cloud is reported by third parties | F | [8][9][10][37] |
| OpenCode is MIT, sells Go at US$ 10 and Teams at US$ 20/seat | F | [11][12] |
| OpenCode reported two break-even weeks on Go | F | [13] |
| Warp Business costs US$ 45–50/seat with SAML SSO | F | [14] |
| A 2 vCPU/4 GB sandbox costs ~US$ 0.1656/h at E2B and Daytona | F | [15][16] |
| 52% of 900 leaders had an agent incident; 9.5% have a named owner | F | [17] |
| 87% have an agent; 60% have >10; 12.5% trace the full chain | F | [18] |
| The agent governance category raised US$ 1.9B in 2026 (through Nov.) | F | [19] |
| Sentry has 10k+ self-hosted orgs under FSL and reported US$ 100M ARR in 2024 | F | [20][21] |
| GitLab has US$ 955M revenue and 87.4% gross margin | F | [22] |
| Supabase has ~US$ 251M annualized and 250k+ payers | F | [23][24] |
| Median open source→paid conversion is 2% | F (third-party benchmark) | [25] |
| Median SSO tax is +150% | F | [26] |
| Entry support costs 15–20% of the license | F | [27] |
| Anthropic does not allow third-party Claude.ai login; API key is the path, but running unmodified Claude Code with the user's own login is allowed | F | [28][29] |
| Sheeps should charge per seat, not per agent | **I** | analysis |
| The initial ICP is a tech lead with 2+ agents and 3–15 devs | **I** | analysis |
| The defensible ARPA is US$ 120/month | **I** | analysis |
| The **total** agent governance market is US$ 0.79B in 2026 | F (vendor research) | [19] |
| Sheeps can reach US$ 275k–820k ARR in 3 years | **I** | modeling |

---

## 13. Sources

All consulted on **2026-11-25**, unless stated otherwise.

1. agentes.chat — plans and pricing. https://agentes.chat/pricing
2. OpenBot — pricing. https://openbot.run/pricing
3. OpenBot — commercial license. https://openbot.run/commercial-license
4. MausBot — pricing. https://mausbot.com/pricing
5. MausBot — cloud plans. https://mausbot.com/pro (and revenue report: https://aiolum.com/story/mausbot)
6. xAI — The X Subscription, pricing. https://docs.x.ai/x-subscription/pricing
7. xAI — pricing. https://x.ai/pricing
8. Herdr — "Herdr is joining Y Combinator. The runtime stays open." 2026-08-06. https://herdr.dev/blog/herdr-is-joining-y-combinator/
9. Herdr — "Herdr raised a $6M seed." 2026-09-08. https://herdr.dev/blog/herdr-raised-a-seed
10. Herdr — site, core, marketplace. https://herdr.dev/ · https://herdr.dev/core/ · https://herdr.dev/docs/marketplace
11. OpenCode — product and pricing. https://opencode.ai/
12. OpenCode — pricing guide (Go/Go Plus/Go Teams). https://everpod.ai/guides/opencode-pricing
13. SFEIR — "OpenCode, l'agent de code open source d'Anomaly" (300k Go subscribers; break-even). https://www.sfeir.com/articles/opencode-agent-code-open-source-anomaly
14. Warp — pricing. https://www.warp.dev/pricing
15. E2B — billing and limits. https://docs.e2b.dev/billing
16. Daytona/E2B — hourly price comparison. https://www.agent37.com/blog/e2b-vs-daytona
17. VentureBeat — "The State of AI Agent Security 2026" (Oct/2026). https://a.storyblok.com/f/291065726298681/x/0c9e5fc96a/the-state-of-ai-agent-security-2026_-october-update.pdf
18. Salt Security — "AI and API Security Trends 2026 (H2)", via BankInfoSecurity. https://www.bankinfosecurity.com/enterprises-struggle-to-track-ai-agent-actions-a-33096
19. New Market Pitch — AI governance funding; Coherent Market Insights — market size. https://newmarketpitch.com/blogs/news/ai-governance-funding-trends · https://www.coherentmarketinsights.com/industry-reports/ai-agent-governance-and-control-plane-market
20. Sentry — licensing (FSL). https://open.sentry.io/licensing
21. Sentry — "Sentry is now Fair Source" (10k+ orgs, US$ 100M ARR). https://blog.sentry.io/sentry-is-now-fair-source
22. GitLab — FY2026 results. https://ir.gitlab.com/news/news-details/2026/GitLab-Reports-Fourth-Quarter-and-Full-Year-Fiscal-Year-2026-Financial-Results-Board-of-Directors-Authorizes-400-million-for-Share-Repurchase-Program/default.aspx
23. Sacra — Supabase revenue. https://sacra.com/c/supabase
24. Sacra — Supabase at US$ 170M/year (ARPC, payers). https://sacra.com/research/supabase-170m-year-growing-221-yoy/
25. Culta — Developer Tools Benchmarks 2026 (OSS→paid conversion 2%). https://culta.ai/benchmarks/devtools-benchmarks
26. Access Creep — "you paid the SSO tax" (median +150%). https://www.accesscreep.com/read/sso-tax
27. Monetizely — open-source support (15–30% of license). https://www.getmonetizely.com/articles/what-support-slas-should-you-offer-for-different-open-source-pricing-tiers
28. Anthropic — Claude Code legal and compliance. https://code.claude.com/docs/en/legal-and-compliance
29. The Register — Anthropic restricts subscription OAuth in third-party tools (2026-02-20 and 2026-04-06). https://www.theregister.com/software/2026/02/20/anthropic-clarifies-ban-on-third-party-tool-access-to-claude/5014546
30. Dbggr — "Using your Claude or ChatGPT plan in coding tools" (rules per tool, Oct/2026). https://dbggr.dev/articles/claude-chatgpt-subscription-coding-tools
31. Langfuse — pricing. https://langfuse.com/pricing
32. LangSmith — pricing. https://www.langchain.com/pricing
33. Arthur AI / IBM / Credo — public prices and estimates. https://aicompliancevendors.com/blog/ai-governance-platform-pricing-2026
34. n8n — Sustainable Use License and ARR. https://docs.n8n.io/sustainable-use-license · https://getleadwave.io/dossier/n8n
35. Scarf — opt-in telemetry and privacy. https://docs.scarf.sh/faq · https://research.swtch.com/telemetry-opt-in
36. Herdr — plugins and trust boundary. https://herdr.dev/docs/plugins
37. Tom Rochette — Herdr analysis (Herdr Cloud in waitlist). https://blog.tomrochette.com/agents/orchestration/herdr/
38. CISA — Secure by Design (SSO/logging at no extra cost). https://www.cisa.gov/securebydesign

---

## 14. One page for the founder

**Thesis:** Sheeps does not sell an agent, a model or a terminal. It sells **the certainty that the agent's work was authorized, recorded and can be proven**.

**Free product:** complete for one shepherd. Apache-2.0. No account. No telemetry. Works with the runtime the person already uses.

**First paid product:** Team, US$ 12–15/seat, minimum 3. Sells a shared fence, an approval queue and a single trail. Launches in 3–6 months, with 10 design partners.

**Second:** Cloud, US$ 29–39/org or per sandbox hour. Only if margin exceeds 45%. Compute partner, not datacenter owner.

**Third:** Enterprise, US$ 20–40k/year. Self-hosted, SCIM, SIEM, SLA. SSO comes from Team onward. Only after SOC 2 and 3 customers willing to sign a letter of intent.

**The risk that kills it:** Herdr launching the same layer. Mitigation: be portable, integrate deeply, keep the receipt as an open format and the policy in the customer's repository. If Herdr wins, Sheeps still has value as an evidence layer — or as an acquisition.

**The number that decides:** 10 paying teams in 6 months. If it does not come, the problem is not price; it is that the approval pain is not yet large enough for this ICP. Go back to the problem, not to the discount.

**The positioning sentence:**

> "Your agents already work. Sheeps makes them work under your fence — and delivers a signed receipt for every mission."
