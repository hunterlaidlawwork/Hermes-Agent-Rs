# Official Hermes app — what is public, what is not

Measured 2026-12-18 against github.com/NousResearch (121 repos) and hermes-agent @ ce0338f.

- Phone app (Android/iOS): **no source published**. No Kotlin/Gradle/Android project in any Nous repo. Only the connector
  plugin (`plugin-catalog/hermes-mobile-app-connector.yaml`) and docs (`apps/docs/content/en/user-guide/mobile.md`) are public.
  Phone parity comes from the APK in `re/official-apk/` plus the desktop's compact/mobile layout.
- Desktop app: **public**, `apps/desktop` (Electron + React, 2049 .tsx), tokens in `apps/shared/src/theme-presets.ts`,
  design rules in `apps/desktop/DESIGN.md`. Local sparse clone: `re/nous-src/hermes-agent/`.

## Desktop facts (from source)
- Sidebar width 14.8125rem (237px). Default theme `nous`, system sans + system mono.
- Sidebar nav order (`app/chat/sidebar/simplified-global-nav.tsx`): Chats, Agents(/profiles), Connections, Hermes Market(/capabilities),
  Library(/artifacts), Routines(/cron), Inbox, Settings.
- Routes (`app/routes.ts`): new chat, settings, command-center, connections, capabilities, messaging, webhooks, artifacts, cron,
  inbox, profiles, agents, starmap, session-import, design-system.
- Dark palette: background #0d1117, foreground #e6edf3, card/sidebar #010409, muted #1a1e24, mutedFg #7d8590, popover #161b22,
  primary/ring #4a84fe (fg #161616), secondary #1d2e4f, accent #17243a, border #30363d, destructive #f85149, user bubble #07162c.
- Light palette: background #fff, fg #1f2328, card/sidebar #f6f8fa, primary #0053fd, border #d0d7de, user bubble #dae7fd.

## Correction: what the running desktop actually looks like (screenshot of v1.0.7, 2026-12-18)
Not the GitHub-blue preset. Near-black violet theme, THREE columns:
1. Nav rail (~200px): logo "Hermes Agent" + search, Chats, Agents, Connections, Hermes Market, Library, Routines, Inbox; bottom: Notifications, Settings.
2. Chats panel (~340px): title "Chats" (Oswald), New chat button (CTRL N) + agent picker, "Agents" + count badge, "This device · Connected",
   agent cards (avatar, name, one-line description), selected agent expands to its chats with relative times.
3. Stage: tab strip ("Untitled chat" + "+"), centered "Welcome back." (Oswald) + "What would you like your agent to work on?",
   composer: "+", text, model chip, reasoning ("Med"), mic, violet round send button. Status bar: Home | Off | v1.0.7.
Measured pixels: main #0d0718, rail #0d0815, panel #120c1d, card #161021, active nav #241e2d, composer #1a1720, badge #281352, heading #f3e8ff.
Fonts shipped in apps/desktop/src/fonts: Oswald.ttf (display), MonaSans.ttf (body), JetBrainsMono (mono). Copied to assets/fonts/desktop/.
