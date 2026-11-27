<p align="center"><img src="assets/icons/icon-128.png" width="96" alt="X Ware"></p>

# X Ware

**Let an AI agent use a VMware virtual machine the way a person does** — look at the screen, move the mouse, click, drag, scroll and type.

X Ware is an [MCP](https://modelcontextprotocol.io) server for macOS + VMware Fusion. An agent such as Claude Code calls its tools; a small program inside the guest turns them into real mouse and keyboard input.

> **Status: early.** Windows guests work end to end. Linux guests, GPU capture, recording, OCR and the installer UI are not done. Everything below says plainly what was measured and what was not. Code comments and the design notes in [`.plan/xware.md`](.plan/xware.md) are in Korean.

## How it fits together

A one-page illustrated version (Korean): [`docs/architecture.html`](docs/architecture.html).

```
 macOS host                                              VMware guest (Windows)
┌──────────────────────────────────────────────┐        ┌──────────────────────────────┐
│  AI agent (Claude Code, Codex, …)            │        │  desktop, Explorer, apps …   │
│      │ MCP over stdio                        │        │        ▲ real mouse/keyboard │
│      ▼                                       │        │        │ screen, UI tree     │
│  xware-mcp ── hub.sock (0600) ── hub ◄───────┼── TCP ─┼── xware-agent.exe            │
│      │                         (one, long-   │ 47810  │   (dials out to the host)    │
│      │                          lived)       │        │                              │
│      └── vmrun ──────────────────────────────┼────────┼─► power, snapshots,          │
│          (slow: seconds per call)            │        │   planting the agent         │
└──────────────────────────────────────────────┘        └──────────────────────────────┘
```

| Part | What it does |
|---|---|
| `xware-mcp` | The MCP server the agent starts. One executable, no runtime. Describes the tools and forwards calls. |
| hub | The same executable in `hub` mode. Started automatically, outlives sessions. Guest agents connect to it; every session on the Mac reaches every VM through it. |
| `xware-agent` | Runs inside the guest. Captures the screen, injects input (`SendInput`), reads the UI Automation tree. |
| `vmrun` | VMware's own CLI. Used only for power, snapshots and installing the agent, because each call takes seconds. |

Why the agent dials out instead of listening: measured on a stock setup, a listening agent was blocked twice — by the Windows Firewall prompt in the guest, and by macOS refusing local-network connections from non-Apple binaries. The outbound direction needed no approval on either side.

## Tools

**Desktop** (through the agent, tens to hundreds of ms): `desktop_info` `windows` `scene` `screenshot` `observe` `wait_for` `focus` `click` `hover` `scroll` `drag` `type_text` `press_key` `window_set` `agent_bench` `sessions` `release`

**Host** (through vmrun, seconds): `host_status` `vm_state` `vm_start` `vm_stop` `vm_suspend` `vm_screenshot` `snapshot_list` `snapshot_create` `snapshot_revert` `snapshot_delete` `agent_install`

Built so that a model needs **one turn per step**:

- **`scene` numbers what can be clicked.** Models read pictures well but estimate coordinates badly, so the agent returns the clickable controls of a window as numbered targets with exact screen coordinates (optionally drawn on the picture), and `click` takes a number.
- **Every gesture reports what it caused.** The agent watches the screen until it settles and returns what changed, which windows opened or closed and what is in front — in the same result. `see` adds a crop of the change, `targets` the next scene, `until` waits for the window or text the gesture is supposed to bring about.
- **No fixed sleeps.** `wait_for` runs inside the guest and returns the moment its condition holds.
- **GPU capture when available** (DXGI Desktop Duplication, 24–66 ms for a full 2152×1352 frame under emulation), GDI otherwise; `agent_bench` says which and why.

Measured with these tools only, no screenshots: open Notepad, write, Save As, close — 6 calls, 9.3 s. Tile three windows and minimize two — 6 calls, 3.1 s.

Design rules the tools follow:

- **One coordinate space**: physical pixels of the guest screen. A scaled screenshot carries `screenPxPerImagePx`.
- **Coordinates always work.** `observe` (UI Automation) is a shortcut, never a requirement — custom-drawn apps expose little or nothing.
- **A drag is one call** that owns press, moves and release. There is no separate mouse-down/up, so a button can never be left held.
- **Results report what was measured**, not what was hoped: where the cursor really was, whether the typed text is really in the field (`textFound`), whether the button really came back up.
- **Several sessions, one desktop**: a guest has one mouse and keyboard. The session sending gestures holds them; others get `desktop_busy` naming the holder, and can still look.
- **Every tool takes `vm`**, so several VMs can be driven side by side.

## Build

Requires Rust, macOS, VMware Fusion, and for the Windows agent a MinGW cross toolchain (`brew install mingw-w64`, `rustup target add x86_64-pc-windows-gnu`).

```sh
cargo build --release -p xware-mcp
cargo build --release --target x86_64-pc-windows-gnu -p xware-agent
```

## Use

1. **Credentials.** `vmrun` needs the guest account (and the VM password if the VM is encrypted). Provide them as environment variables, through a dotenv file (see [`.env.example`](.env.example)), or in the macOS keychain under service `xware`. They are never returned by a tool or written to a log.
2. **Register** the server with your agent, for example:
   ```sh
   claude mcp add xware -s user -- /absolute/path/to/target/release/xware-mcp
   ```
3. **Install the agent** into a running, logged-in Windows guest: call the `agent_install` tool. It copies four files to `C:\xware` and starts the agent, which then calls in to the Mac.
4. Call `desktop_info`, then `screenshot`, and go.

You can also call any tool by hand, without an agent:

```sh
xware-mcp call host_status
xware-mcp call agent_install
xware-mcp call screenshot '{"region":{"x":0,"y":0,"w":800,"h":400}}' --image shot.jpg
XWARE_SESSION=me xware-mcp call click '{"x":400,"y":300}'
```

## Security model

- The guest agent opens no port. It connects out to the hub and both sides prove they hold a per-VM token (HMAC challenge–response) before anything else is exchanged; the token itself is never sent.
- The hub accepts agent connections only from VMware's virtual networks, and sessions only through a `0600` Unix socket.
- Irreversible host actions (`vm_stop`, `snapshot_revert`, `snapshot_delete`) are written to a journal before they are sent and are never retried automatically.
- X Ware gives an agent the same reach a person at that keyboard has. Use a VM you can afford to lose, and take a snapshot first.

## Known limits

- The agent is built for x86-64 Windows. On an ARM64 guest it runs under emulation (that is where the timings in the notes come from). A native ARM64 build has not been made.
- The agent runs as a normal user, so it cannot see or click a UAC prompt or the lock screen (they live on the secure desktop), and input it sends to windows running as administrator may be dropped (not measured). The host has a second route that does reach the secure desktop — VMware's `vmcli MKS` captured a UAC prompt and answered it from outside the VM — but it is not wrapped as a tool yet.
- Only tested at 100% display scale, on one monitor, with one VM.
- `vmrun` takes passwords as command-line arguments, so they are visible in `ps` on the Mac while a call runs.
- Not implemented: Linux guests, screen recording, OCR, clipboard, file transfer, autostart verification.
- There is no status/installer app yet. An Electron prototype existed in the first commit and was removed; a Rust (Tauri) app is planned.

## License

Not chosen yet. Until a license file is added, all rights are reserved.
