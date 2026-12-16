# tab

**TAB Annihilates Backlogs.**

A modular work queue for engineers, designers and PMs. Connectors bring in everything that needs you (GitHub reviews and CI failures, email, Grafana alerts, work from Linear, Sentry and Notion, your own tasks, AI agents waiting on input). tab ranks it deterministically, refines it with your own instructions through Claude Haiku, and gives you one keyboard-driven place to work through it.

Built with [Tauri 2](https://tauri.app) (Rust core) and React.

See [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) for the design and the phased plan, and [docs/RELEASING.md](docs/RELEASING.md) for cutting a release and setting up signing.

## Moving around the desktop app

Open the command palette with **⇧⌘P** or **⌘K** to find a command or an open work item. Use ↑ and ↓ to choose a result, Return to open it, and Esc to go back. On Windows and Linux use Ctrl in place of ⌘.

| Action | Shortcut |
| --- | --- |
| New chat | ⌘N |
| Show or hide the sidebar | ⌘/ |
| Settings | ⌘, |
| Work, Projects, Reviews (with GitHub), Connections, Workflows | ⌘1 through ⌘5 |

Drag the edge of the Work queue to resize it. Double-click the edge to restore its default width. Tab remembers the width and sidebar visibility across launches. The last 30 unfinished replies in existing threads and project coordinator chats stay in memory until you close or reload the window.

## What works today

- **Projects** opens on Overview. Choose a count to see threads awaiting input, work in progress, linked pull requests or open items. Open a request to answer an agent, review a pull request or decide a workflow approval. Threads includes the coordinator and project conversations.
- **Project workflows** lists workflows scoped to this project and shared workflows that ran on its items. New workflows start disabled with the project condition filled in. Editing a shared workflow affects every project that uses it.

- **Work** groups open threads into **Needs you**, **Running** and **Resume**, above the ranked inbox. Open the **Queue** menu to filter by section, or choose **Queue** again to clear the filter. Active follow-ups appear independently. Pin a row on this device to keep it handy even without a chat. Use `j`/`k` to move, `e` for done, `s` to snooze, `r` to review, `n` for a new chat and `/` to search.
- **Item view** keeps the title and actions above a single row of tabs. Expand the chevron next to the title to see the full title, move the item to a project, or inspect session details. **Details** shows the original item. Email opens directly on the message.
- **Results** shows screenshots, HTML previews, pull requests, decisions, questions and blockers. The view extracts them locally from each reply. Use **Full reply** for one turn or **Transcript** for the whole chat. Approvals and errors stay visible. Set the default view and reply length in **Settings → General**. In the browser dev server, open `/?showcase=results` for a sample.
- **Pull requests** collects GitHub PRs from the thread and attached context. Merged PRs stay in history and are hidden from the task list until you choose **Show merged**. The chat marks when each PR first appeared. Use **Timeline → Show in chat** to return to the original turn. Click a PR to inspect the diff, then **Back to chat** or **Esc** to return. In task chats, **Autofix** asks the agent to handle new comments, open review threads, failed checks and conflicts. The agent can push fixes and reply. Watches stop on merge or close. Set the default for new context PRs in **Settings → General**. Try the sample at `/?showcase=pulls`.
- **Usage rings** show the remaining allowance for each active agent’s tightest limit. Hover or focus a ring for the reset time, or click for all limits and spend.
- **Context** opens with `c` outside the composer. Search the item's sources, suggestions, files, links and chat highlights. Press Enter to open a match. Use **+** to share a queue item or link with the agent. Suggested items stay separate until attached.
- **New chat**: "work on the checkout incident" becomes a tab task with its own session. The agent can find the ticket or PR in your queue and attach it as context.
- **Agents**: Claude Code (driven through its official CLI with your own login) or OpenCode (tab starts `opencode serve` and follows its event stream). Streaming text, tool calls and results, cost, stop, and approvals routed to you.
- **tab's own connection**: tasks and scheduled tasks with priority (low → urgent) and due times, created by you or by agents.
- **Tab's local MCP server** requires a bearer token. Tab connects its agents automatically. Eligible local chats can call `tab_present` to hand off outputs, `tab_list_threads` to see their task and follow-ups, and `tab_register_thread` with a title and optional starting prompt. Without a prompt, use `tab_start_thread` later with the returned thread ID and a prompt. Agent-created follow-ups cannot launch more agents.
- **Coordinator retrieval** uses `tab_search_threads` to find user and assistant passages within the coordinator's project. Results include the task, date and message ID. Keyword search works offline, with semantic ranking when the local embedding index is enabled.
- **Session preferences** use `tab_get_settings` and `tab_update_settings`. Changes require approval and are limited to the chat view, brief replies, suggested replies and workflow ideas.
- **Connections**: tab (tasks), GitHub, email (IMAP) and Grafana are built in; Linear, Notion, Sentry, Atlassian (Jira and Confluence), Stripe and Vercel connect through their remote MCP servers with one sign-in, from built-in manifests (Linear, Notion and Sentry also fill the queue; the rest give agents tools). Installed and Marketplace tabs, a detail page per connection (settings, kinds of work, declared rate budget), and API usage: live budgets per bucket, provider-reported limits, usage by caller and purpose, and the full audit log.
- **Rate budgets for every connector**: connectors declare their provider's limits; the gateway tracks a sliding window of real usage and bursts, keeps interactive calls flowing, and defers background work when headroom drops below 30% or after a burst.
- **Cached rich previews**: previews live in SQLite and in a persisted React Query cache, so rendering never waits on an API. A background refresher updates stale previews only when budgets allow.
- **GitHub module**: a Reviews tab and a built-in VS Code (Monaco) side-by-side diff with line comments posted to the PR. Sample PRs work without a token.
- **Onboarding**: first launch walks through picking and checking an agent, then connections.
- **Hub**: the app runs its own hub (`hub.db`), whose change log is the source of truth; `tab.db` is this device's copy, synced as each change commits and rebuilt from the hub if lost. Its listener is on localhost only; to sync with your other computers, move the hub to tab cloud. Settings → Hub shows CPU, memory, storage, pending changes and connected devices.
- **Settings** has searchable categories and back and forward navigation. The MCP server page shows the connection details for trusted external clients.

## Develop

Prerequisites: Rust (stable), Node 20+, pnpm, and the [Tauri system dependencies](https://tauri.app/start/prerequisites/) for your OS.

```sh
pnpm install
pnpm tauri dev
```

Optional environment variables (the Settings and Connections tabs can set these too):

```sh
export ANTHROPIC_API_KEY=...   # enables the Haiku ranking layer
export GITHUB_TOKEN=...        # enables the GitHub connector (notifications + repo read)
```

UI-only iteration without the desktop shell: `pnpm dev` and open http://localhost:1420. The UI falls back to an in-memory mock backend (`src/lib/mock.ts`).

### Working on tab from inside tab

`pnpm dev:tab` runs a dev build that sits beside the installed app instead of sharing with it:

- **Its own identity.** It's built with `src-tauri/tauri.dev.conf.json` merged in: app id `dev.tab.dev`, window "tab (dev)", so it has its own `tab.db`, `hub.db` and `config.json`. It listens on its own ports (MCP from 47921, hub from 47950; the installed app uses 47821 and 47850) and Vite on 1430. Its sandbox keeps agents out of the installed app's folders as well as its own. Pass `--copy-config` the first time to start from the installed app's connections.
- **UI changes hot-reload.** The backend keeps running, so agent chats carry on.
- **Rust changes rebuild in the background** while the last good build keeps running (a failed build leaves it running). The app restarts onto the new build once no agent turn is running, so saving never cuts an agent off mid-turn. Press `r` to restart now anyway: tab resumes the cut-off turns when it comes back (the conversation continues, and the agent redoes the tool call that was interrupted). `b` rebuilds, `q` quits.

`pnpm tauri dev --config src-tauri/tauri.dev.conf.json` gives the same identity with Tauri's own watcher, which restarts on every Rust save. Plain `pnpm tauri dev` shares the installed app's folders, so quit one before starting the other.

The dev build's agents still can't edit the checkout it runs from (a half-written edit can blank the window or break the next build), and are told to work in a worktree:

```sh
git worktree add ../tab-<topic> -b <branch> origin/main
```

The installed app's agents can edit the checkout directly; the dev build picks the changes up as above.

## Test

```sh
cargo test -p tab-core   # core: store, search, graph, gateway, ranking, engine
cargo test -p tab-domain -p tab-protocol -p tab-hub   # shared logic, protocol, hub
scripts/storage-tests.sh # full storage suite (conformance, property tests); --perf, --cov
pnpm typecheck           # UI
pnpm proto               # regenerate TypeScript from the .proto after changing it
```

Config and data live in the OS app config/data directories (`config.json`, `tab.db`).

## Layout

```
crates/tab-domain    pure logic shared by every place a hub runs (builds for Wasm)
crates/tab-protocol  hub messages: Protobuf, no gRPC (builds for Wasm)
crates/tab-store     hub storage trait, SQLite and in-memory backends, conformance suite
crates/tab-hub       the hub: answers clients on any store; local <-> cloud migration
crates/tab-core      desktop engine: connectors, gateway, ranking, SQLite store (no Tauri dependency)
crates/tab-runner    tab, headless: a hub's cloud runner (runs in tab cloud)
src-tauri         desktop shell: commands + event forwarding
src               React UI: design system (src/design) and modules (src/modules)
docs              architecture and plan
```

## License

[FSL-1.1-MIT](LICENSE.md), the Functional Source License. You can read, run, modify and redistribute tab for anything except offering a competing commercial product or service. Each version becomes MIT two years after it's released.
