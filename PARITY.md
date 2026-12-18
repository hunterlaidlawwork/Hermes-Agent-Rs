# Parity tracker: original Hermes -> Rust

Measured 2026-12-18 from the installed gateway (`tui_gateway/*.py`): every RPC method the official
apps can call. `[x]` = the Rust app already speaks it. Regenerate by re-running the grep in PLAN.md.

Scope facts (measured, not estimated):
- 160 RPC methods registered through the common decorators (more exist behind other decorators).
- The Hermes Python workspace is about 1.18 million lines (includes tests and generated files).
- The Rust app speaks 14 of them today (see the checkboxes).

Staging:
1. Client parity: every method above gets a Rust screen or action (this file is the checklist).
2. Bake-in: link the Rust repos from github.com/hunterlaidlawwork as crates (see PLAN.md map).
3. Agent core in Rust: replace the Python gateway module by module behind the same JSON-RPC, so the
   Rust apps never change. Start with session store + prompt loop, then tools, then plugins.

## Methods by area

Regenerate: `tools/parity.sh`.

### approval
- [x] approval.pending
- [x] approval.respond

### ] approval
- [ ] approval.received

### ] billing
- [ ] billing.state
- [ ] billing.step_up

### ] bot_delivery
- [ ] bot_delivery.list

### ] bot_relay
- [ ] bot_relay.deliver
- [ ] bot_relay.outbox.drain
- [ ] bot_relay.reply
- [ ] bot_relay.roster.sync

### ] browser
- [ ] browser.manage

### ] clarify
- [ ] clarify.lock

### ] client
- [ ] client.activity
- [ ] client.capabilities

### ] cli
- [ ] cli.exec

### ] clipboard
- [ ] clipboard.paste

### ] command
- [ ] command.dispatch

### ] complete
- [ ] complete.path
- [ ] complete.slash

### ] config
- [ ] config.get
- [ ] config.set
- [ ] config.show

### ] connection
- [ ] connection.respond

### connectors
- [x] connectors.accounts
- [x] connectors.catalog

### ] connectors
- [ ] connectors.accounts.remove
- [ ] connectors.accounts.rename
- [ ] connectors.connect
- [ ] connectors.list
- [ ] connectors.operation.status
- [ ] connectors.operation.wake
- [ ] connectors.policy.get
- [ ] connectors.policy.set
- [ ] connectors.tools

### ] cron
- [ ] cron.manage

### ] delegation
- [ ] delegation.pause
- [ ] delegation.status

### ] diagnostics
- [ ] diagnostics.share_nous

### ] display
- [ ] display.install
- [ ] display.lease.acquire
- [ ] display.lease.release
- [ ] display.observe
- [ ] display.start
- [ ] display.status
- [ ] display.stop
- [ ] display.switchSandboxImage
- [ ] display.thumbnail

### ] file
- [ ] file.attach

### ] free_tier
- [ ] free_tier.ack_notice
- [ ] free_tier.challenge_result
- [ ] free_tier.claim_nudge
- [ ] free_tier.provision
- [ ] free_tier.status

### ] gateway
- [ ] gateway.capabilities

### ] groups
- [ ] groups.capabilities

### ] handoff
- [ ] handoff.fail
- [ ] handoff.state

### ] image
- [ ] image.attach
- [ ] image.attach_bytes
- [ ] image.detach
- [ ] image.generate
- [ ] image.render

### ] input
- [ ] input.detect_drop

### ] insights
- [ ] insights.get

### ] llm
- [ ] llm.oneshot

### machine
- [x] machine.facts

### ] mcp
- [ ] mcp.catalog

### ] model
- [ ] model.disconnect
- [ ] model.save_key

### model
- [x] model.options

### ] onboarding
- [ ] onboarding.set_run
- [ ] onboarding.skip
- [ ] onboarding.start
- [ ] onboarding.state

### ] paste
- [ ] paste.collapse

### ] pdf
- [ ] pdf.attach

### ] pet
- [ ] pet.cancel

### ] plugins
- [ ] plugins.catalog.lookup

### plugins
- [x] plugins.manage

### ] preview
- [ ] preview.restart

### ] profiles
- [ ] profiles.configure
- [ ] profiles.create
- [ ] profiles.describe
- [ ] profiles.get_asset
- [ ] profiles.set_asset

### profiles
- [x] profiles.list

### ] project
- [ ] project.facts

### ] projects
- [ ] projects.discover_repos
- [ ] projects.project_sessions
- [ ] projects.record_repos
- [ ] projects.tree

### ] prompt
- [ ] prompt.background
- [ ] prompt.btw

### prompt
- [x] prompt.submit

### ] request
- [ ] request.answer

### ] session
- [ ] session.active_list
- [ ] session.archive
- [ ] session.branch_stored
- [ ] session.close
- [ ] session.compress
- [ ] session.control
- [ ] session.control.read
- [ ] session.delete
- [ ] session.events.since
- [ ] session.events.stats
- [ ] session.foreign.import
- [ ] session.foreign.list
- [ ] session.foreign.preview
- [ ] session.interrupt
- [ ] session.most_recent
- [ ] session.set_hidden
- [ ] session.title
- [ ] session.workspace.move

### session
- [x] session.create
- [x] session.list
- [x] session.resume

### ] setup
- [ ] setup.runtime_check
- [ ] setup.status

### ] shared_metrics
- [ ] shared_metrics.desktop_daily
- [ ] shared_metrics.desktop_dislike
- [ ] shared_metrics.desktop_feature_use
- [ ] shared_metrics.desktop_friction
- [ ] shared_metrics.desktop_long_frames
- [ ] shared_metrics.desktop_onboarding
- [ ] shared_metrics.set
- [ ] shared_metrics.slash_command
- [ ] shared_metrics.startup_latency
- [ ] shared_metrics.status
- [ ] shared_metrics.update_run

### shell
- [x] shell.exec

### skills
- [x] skills.manage

### ] slash
- [ ] slash.exec

### ] spawn_tree
- [ ] spawn_tree.list
- [ ] spawn_tree.load
- [ ] spawn_tree.save

### ] subagent
- [ ] subagent.interrupt
- [ ] subagent.list
- [ ] subagent.roster
- [ ] subagent.steer
- [ ] subagent.tail

### ] subscription
- [ ] subscription.preview

### ] system
- [ ] system.battery

### ] vault
- [ ] vault.add
- [ ] vault.list
- [ ] vault.lock
- [ ] vault.preview.fill
- [ ] vault.remove
- [ ] vault.sources
- [ ] vault.source.set
- [ ] vault.unlock

### ] verification
- [ ] verification.status

### ] voice
- [ ] voice.record
- [ ] voice.toggle
- [ ] voice.tts

### ] wake
- [ ] wake.feed
- [ ] wake.pause
- [ ] wake.resume
- [ ] wake.start
- [ ] wake.status
- [ ] wake.stop

