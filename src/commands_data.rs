// Generated 2026-12-18. CLI table: `hermes --help` (74 commands). noname table: strings in ~/.local/bin/noname;
// names for entries whose binary text carries only a description are inferred from that description.
pub const HERMES_CLI: &[(&str, &str)] = &[
    ("chat", "Interactive chat with the agent"),
    ("model", "Select default model and provider"),
    ("moa", "Configure Mixture of Agents provider/model slots"),
    (
        "fallback",
        "Manage fallback providers (tried when the primary model fails)",
    ),
    (
        "worktree",
        "Audit and reclaim accumulated git worktrees and merged branches",
    ),
    (
        "browser",
        "Real-profile browsing helpers (close a browser locking its profile)",
    ),
    (
        "secrets",
        "Manage external secret sources (Bitwarden, 1Password)",
    ),
    (
        "egress",
        "Manage the iron-proxy egress credential-injection firewall",
    ),
    (
        "migrate",
        "Move over from another agent, or migrate retired models and deprecated settings",
    ),
    (
        "codex-runtime",
        "Manage the optional codex app-server runtime (migrate MCP config)",
    ),
    ("gateway", "Messaging gateway management"),
    ("proxy", "Local OpenAI-compatible proxy to OAuth providers"),
    ("lsp", "Language Server Protocol management"),
    ("setup", "Interactive setup wizard"),
    ("whatsapp", "Set up WhatsApp integration"),
    (
        "whatsapp-cloud",
        "Set up WhatsApp Business Cloud API integration",
    ),
    (
        "slack",
        "Slack integration helpers (manifest generation, etc.)",
    ),
    (
        "send",
        "Send a message to a configured platform (scripts, cron jobs, CI).",
    ),
    ("logout", "Clear authentication for an inference provider"),
    ("auth", "Manage pooled provider credentials"),
    ("status", "Show status of all components"),
    (
        "pause",
        "Emergency stop: pause cron/kanban dispatch and new gateway turns",
    ),
    ("resume", "Lift the emergency stop set by `hermes pause`"),
    ("cron", "Cron job management"),
    ("webhook", "Manage dynamic webhook subscriptions"),
    (
        "peer",
        "Bot-to-bot DMs across machines (peer Hermes gateways)",
    ),
    (
        "portal",
        "Set up Nous Portal (login, model pick, Tool Gateway); see also `portal info`",
    ),
    (
        "kanban",
        "Multi-profile collaboration board (tasks, links, comments)",
    ),
    (
        "project",
        "Manage projects (named, multi-folder workspaces)",
    ),
    ("hooks", "Inspect and manage shell-script hooks"),
    ("doctor", "Check configuration and dependencies"),
    ("verify", "Detect a project's run recipe and smoke-test it"),
    (
        "security",
        "Supply-chain audit (OSV.dev) for venv, plugins, and MCP servers",
    ),
    (
        "approvals",
        "Approval-prompt tools (mine history into allowlist proposals)",
    ),
    ("dump", "Dump setup summary for support/debugging"),
    (
        "debug",
        "Debug tools — upload logs and system info for support",
    ),
    ("backup", "Back up Hermes home directory to a zip file"),
    (
        "checkpoints",
        "Inspect / prune / clear ~/.hermes/checkpoints/",
    ),
    ("import", "Restore a Hermes backup from a zip file"),
    ("cloud", "Move this Hermes into a Hermes Cloud agent"),
    ("config", "View and edit configuration"),
    ("skin", "List, switch, and tweak skins"),
    ("console", "Open the safe Hermes command console"),
    ("pairing", "Manage DM pairing codes for user authorization"),
    ("skills", "Search, install, configure, and manage skills"),
    (
        "bundles",
        "Create, list, and manage skill bundles (aliases for multiple skills)",
    ),
    (
        "machines",
        "Add, list, and test saved machines (shared with Desktop and Webapp)",
    ),
    ("plugins", "Manage and validate plugins"),
    (
        "plugins auto",
        "Shortlist plugins/skills/apps/MCP/agents for a query (auto-use router, kill switch)",
    ),
    (
        "curator",
        "Background skill maintenance (curator) — status, run, pause, pin",
    ),
    ("pets", "Browse, install, and select petdex animated pets"),
    ("clipboard", "Read this machine's clipboard (device-local)"),
    ("journey", "Timeline of learned skills + memories over time"),
    ("memory", "Configure external memory provider"),
    ("tools", "Configure which tools are enabled per platform"),
    (
        "computer-use",
        "Manage the Computer Use (cua-driver) backend (macOS/Windows/Linux)",
    ),
    ("mcp", "Manage MCP server connections"),
    (
        "connectors",
        "Manage hosted app connectors and their accounts",
    ),
    (
        "connector-transfer",
        "Process a Desktop file transfer from standard input",
    ),
    (
        "sessions",
        "Manage session history (list, rename, export, prune, delete)",
    ),
    ("insights", "Show usage insights and analytics"),
    (
        "usage",
        "Show account rate-limit windows (the /usage block) without starting a session",
    ),
    (
        "monitoring",
        "Inspect gateway monitoring (health & diagnostics export)",
    ),
    (
        "vault",
        "Manage the local encrypted autofill vault (add/list/rm credentials)",
    ),
    ("update", "Update Hermes Agent to the latest version"),
    ("uninstall", "Uninstall Hermes Agent"),
    (
        "acp",
        "Run Hermes Agent as an ACP (Agent Client Protocol) server",
    ),
    (
        "profile",
        "Manage profiles — multiple isolated Hermes instances",
    ),
    (
        "completion",
        "Print shell completion script (bash, zsh, or fish)",
    ),
    ("dashboard", "Start the web UI dashboard (deprecated)"),
    (
        "serve",
        "Start the Hermes backend server (headless; powers the desktop app and remote backends)",
    ),
    ("webapp", "Open the Hermes Desktop workspace in a browser"),
    ("desktop", "Build and launch the native desktop app"),
    ("logs", "View and filter Hermes log files"),
    (
        "prompt-size",
        "Show a byte breakdown of the system prompt + tool schemas",
    ),
];
pub const NONAME: &[(&str, &str)] = &[
    ("/btw", "side question, main chat keeps going"),
    (
        "/clear",
        "new session, empty context (moves session files to the clear-folder)",
    ),
    ("/compact", "summarize to free context"),
    ("/model", "switch model / pick a model"),
    ("/effort", "switch effort level / pick the effort level"),
    ("/context", "show context usage"),
    ("/resume", "pick an older session (in this folder)"),
    ("/status", "version, account, model and MCP servers"),
    ("/config", "settings in effect"),
    ("/usage", "plan limits"),
    ("/help", "keys and commands"),
    (
        "/voice",
        "dictate: whisper or parakeet, runs on this machine",
    ),
    (
        "/phone",
        "talk on the phone, the text lands in this input (/phone off to stop)",
    ),
    (
        "/copy",
        "copy the last answer; /copy code copies the last code block",
    ),
    (
        "/tasks",
        "background shells, monitors, agents and workflows",
    ),
    ("/mcp", "mcp servers: reconnect, enable or disable"),
    ("/diff", "all changes in this workspace"),
    ("/rename", "name this session"),
    (
        "/rc",
        "remote-control: continue this session from claude.ai or the app",
    ),
    (
        "/project",
        "project of this chat, shown in the window title",
    ),
    ("/clear-folder", "folder that /clear moves session files to"),
    ("/account", "switch between personal and work account"),
    (
        "/permission-mode",
        "default, accept edits, plan, or bypass for new sessions",
    ),
    ("/theme", "noname themes (NONAME_THEME), terminal opacity"),
];
