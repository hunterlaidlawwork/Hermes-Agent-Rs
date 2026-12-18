# Profiles — stock vs private

Decision (2026-12-18, revised): which profiles ship publicly and which stay Hunter's only.

## Stock — public (18, ship with Hermes-Agent-Rs and every Hermes install)

Source of truth: `hermes-powerkit/assets/team.json` (public repo), built with
`hermes-powerkit build-agents --apply`.

| Profile | Purpose |
|---|---|
| local-models | Run, serve and train local models with LittleBit and GGUF |
| red-team | Attack, audit and harden systems you own |
| web-builder | Build websites, landing pages and storefronts |
| 3d-print-lab | Design, slice, print and repair 3D parts |
| game-dev | Build games and VR/XR experiences |
| repo-engineer | Build, test and ship Rust and software repos |
| researcher | Research questions deeply and cite every claim |
| career | Find jobs and land interviews |
| writer | Write novels, copy and songs |
| sysadmin | Administer the machine, desktop, backups, services, mail |
| orchestrator | Run councils, delegation and shared lobbies |
| automation | Build n8n workflows, scheduled jobs, integrations |
| creative | Design UI, motion, video, illustration, brand assets |
| data-science | Analyze data, build models, run notebooks, SQL |
| finance | Model companies, statements, budgets, invoicing, tax |
| growth | Marketing, SEO, copy, sales outreach, CRM |
| legal | Review contracts, risk, compliance, policy docs |
| productivity | Calendars, email, meetings, notes, documents, tasks |

## Private — Hunter only (never in a public repo, release, skill or screenshot)

| Profile | Why |
|---|---|
| eni | persona / companion (ENI) |
| sable-true-jailbreak | persona / adversarial mentor (Sable) |
| arena-storefront | Hunter's storefront business (Arena / Demiurge) |

## Local only (not shipped, not stock)

| Profile | Why |
|---|---|
| free-google-ai-studio | machine-local free provider seat (model route only) |
| free-openrouter | machine-local free provider seat |
| free-ovhcloud-ai-endpoints | machine-local free provider seat |

## Rules

- Anything whose SOUL/description/persona names Hunter, LO, ENI, Sable or his business stays private.
- Public repos/releases ship only the 18 stock profiles and their public-safe skills.
- Local seat profiles (`free-*`) are created per machine, not shipped.
- Persona/jailbreak skills and private-account plugins are private; generic skills and all
  stack-built plugins ship stock.
