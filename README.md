<p align="center"><img src="assets/icons/icon-128.png" width="96" alt="X Ware"></p>

# X Ware

**Let an AI agent use a VMware virtual machine the way a person does** — look at the screen, move the mouse, click, drag, scroll and type.

X Ware is an [MCP](https://modelcontextprotocol.io) server for macOS + VMware Fusion. An agent such as Claude Code calls its tools; a small program inside the guest turns them into real mouse and keyboard input.

> **Status: early.** Windows guests work end to end, including UAC prompts, the sign-in screen after a reboot, OCR, recording and a status app with a built-in remote control view. Linux guests (GNOME on Wayland, ARM64) can be driven with mouse and keyboard, captured from inside the guest, and read by OCR on the Mac (numbered text targets); they have no window list, accessibility tree, clipboard or recording yet. Everything below says plainly what was measured and what was not. Code comments and the design notes are in Korean.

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
│      ├── vmrun ──────────────────────────────┼────────┼─► power, snapshots,          │
│      │   (slow: seconds per call)            │        │   installing the agent       │
│      └── vmcli (keyboard + screenshot from   ┼────────┼─► UAC prompt, lock screen,   │
│          outside the VM)                     │        │   sign-in screen             │
└──────────────────────────────────────────────┘        └──────────────────────────────┘
```

| Part | What it does |
|---|---|
| `xware-mcp` | The MCP server the agent starts. One executable, no runtime. Describes the tools and forwards calls. |
| hub | The same executable in `hub` mode. Started automatically, outlives sessions. Guest agents connect to it; every session on the Mac reaches every VM through it. |
| `xware-agent` | Runs inside the guest. Captures the screen, injects input (`SendInput`), reads the UI Automation tree. |
| `vmrun` | VMware's own CLI. Used only for power, snapshots and installing the agent, because each call takes seconds. |
| `vmcli` | VMware's other CLI. Sends keys and takes screenshots from outside the guest, so it reaches the screens the agent cannot: UAC prompts, the lock screen, the sign-in screen. |
| X Ware app | A small Tauri window: setup doctor, live screen, VM state, one-click MCP registration, credentials. It only calls `xware-mcp`. |

Why the agent dials out instead of listening: measured on a stock setup, a listening agent was blocked twice — by the Windows Firewall prompt in the guest, and by macOS refusing local-network connections from non-Apple binaries. The outbound direction needed no approval on either side.

## Tools

**Setup**: `doctor` — checks the whole chain (Fusion, VM, credentials, power, VMware Tools, sign-in, guest agent), fixes what it can with `fix: true`, and returns exact steps for the rest. Start here.

**Desktop** (through the agent, tens to hundreds of ms): `desktop_info` `windows` `scene` `screenshot` `observe` `read_text` `wait_for` `focus` `click` `hover` `scroll` `drag` `type_text` `paste_text` `detect` `text_locate` `select_text` `press_key` `window_set` `launch` `clipboard_get` `clipboard_set` `file_put` `file_get` `file_list` `record_start` `record_stop` `record_status` `agent_bench` `sessions` `release`

**Host** (from outside the VM): `host_status` `vm_state` `vm_start` `vm_show_window` `vm_stop` `vm_suspend` `vm_screenshot` `vm_key` `vm_type` `vm_login` `snapshot_list` `snapshot_create` `snapshot_revert` `snapshot_delete` `agent_install`

Built so that a model needs **one turn per step**:

- **`scene` numbers what can be clicked.** Models read pictures well but estimate coordinates badly, so the agent returns the clickable controls of a window as numbered targets with exact screen coordinates (optionally drawn on the picture), and `click` takes a number.
- **Every gesture reports what it caused.** The agent watches the screen until it settles and returns what changed, which windows opened or closed and what is in front — in the same result. `see` adds a crop of the change, `targets` the next scene, `until` waits for the window or text the gesture is supposed to bring about.
- **No fixed sleeps.** `wait_for` runs inside the guest and returns the moment its condition holds.
- **GPU capture when available** (DXGI Desktop Duplication, 24–66 ms for a full 2152×1352 frame under emulation), GDI otherwise; `agent_bench` says which and why.

- **OCR for windows that expose nothing.** `read_text` and `scene` with `ocr: true` return visible text with exact coordinates, using the OCR that ships in Windows.
- **The secure desktop is handled from outside.** When a UAC prompt or the sign-in screen is up, `screenshot` returns a picture taken by the host instead, `vm_key` answers the prompt (`alt+y`), and `vm_login` signs in after a reboot without the password passing through the model.

Measured with these tools only, no screenshots: open Notepad, write, Save As, close — 6 calls, 9.3 s. Tile three windows and minimize two — 6 calls, 3.1 s.

Design rules the tools follow:

- **One coordinate space**: physical pixels of the guest screen. A scaled screenshot carries `screenPxPerImagePx`.
- **Coordinates always work.** `observe` (UI Automation) is a shortcut, never a requirement — custom-drawn apps expose little or nothing.
- **A drag is one call** that owns press, moves and release. There is no separate mouse-down/up, so a button can never be left held.
- **Results report what was measured**, not what was hoped: where the cursor really was, whether the typed text is really in the field (`textFound`), whether the button really came back up.
- **Several sessions, one desktop**: a guest has one mouse and keyboard. The session sending gestures holds them; others get `desktop_busy` naming the holder, and can still look.
- **Every tool takes `vm`**, so several VMs can be driven side by side.

## Install

X Ware ships as **`X Ware.app`** for Apple silicon Macs: the status app, the MCP server and the Windows guest agents (ARM64 and x86-64) in one bundle. Nothing else is needed on the Mac except VMware Fusion; there is no Node.js or other runtime.

1. Open the `.dmg`, drag **X Ware** to Applications, open it from there.
2. The app's **진단** (doctor) page lists what is missing and fixes what it can. **MCP 연결** registers the server with Claude Code in one click, and **설정** stores the VM credentials in the keychain.
3. The app checks for updates by itself (20 s after start, then every 6 hours) and installs one when you click. Updates are accepted only if the feed is signed with the release key built into the app, the download matches the signed hash, and the new bundle's code signature verifies.

Closing the window does not quit X Ware: it stays in the menu bar, where its icon shows the current state and opens the window, any page, or quits.

If the build was not notarized, macOS blocks the first launch of a downloaded copy: right-click the app and choose Open, once.

## Build from source

Requires Rust, macOS, [cargo-zigbuild](https://github.com/rust-cross/cargo-zigbuild) with `rustup target add aarch64-unknown-linux-musl` for the Linux agent, and for the Windows agents a MinGW cross toolchain (`brew install mingw-w64`, `rustup target add x86_64-pc-windows-gnu`) plus [llvm-mingw](https://github.com/mstorsjo/llvm-mingw) for the ARM64 agent (`rustup target add aarch64-pc-windows-gnullvm`, unpack llvm-mingw under `~/.cache/xware-toolchain/`).

```sh
scripts/bundle-app.sh        # X Ware.app + zip + dmg, signed with the identity in .env.release (ad-hoc without one)
scripts/release.sh           # build, sign, (notarize,) sign the update feed and upload — see .env.release.example
```

The version (`x.y.z` in `Cargo.toml`) goes up by one on every commit through `.githooks/pre-commit` (run `git config core.hooksPath .githooks` once after cloning); past 99 the next field goes up. A release publishes the version of the current commit.

The release layout is the one Side X uses: a public storage bucket holding `feed/darwin-arm64.json` (the manifest, ed25519-signed) and `<version>/XWare-<version>-arm64.zip`. The update signing key lives only in `.release-key` on the release machine; **losing or replacing it strands every installed copy**, so keep a backup.

## Use

1. **Register** the server with your agent (the app has a button for Claude Code):
   ```sh
   claude mcp add --scope user xware -- /absolute/path/to/xware-mcp
   ```
2. **Run the doctor.** Ask the agent to call `doctor`, or run it yourself:
   ```sh
   xware-mcp doctor          # what is missing, and how to fix it
   xware-mcp doctor --fix    # also start the VM, sign in, install the guest agent
   xware-mcp doctor --vm "Windows 11"   # when the Fusion library holds more than one VM
   ```
   It tells you exactly what a person has to do (install Fusion, create a Windows VM, store credentials) and does the rest.
3. **Credentials** go in the macOS keychain (service `xware`) through the app, or with the commands the doctor prints. Environment variables and a dotenv file also work (see [`.env.example`](.env.example)). They are never returned by a tool or written to a log.
   - A Windows **user name and password** let X Ware work through VMware (`vmrun`): it can see whether Windows is at the sign-in screen and install the guest agent by itself.
   - A Windows **PIN** alone is enough for an account that signs in with a PIN (typically a Microsoft account, whose password VMware does not accept). X Ware then works through the keyboard: it types the PIN at the sign-in screen and installs the agent by typing one command into the Run dialog. Because it cannot see the screen state by itself in this mode, the caller confirms it first (`vm_screenshot`, then `atSignInScreen` / `desktopShowing`; in the app, the **PIN으로 로그인** and **키보드로 설치** buttons).
4. Ask for what you want done in the VM.

You can also call any tool by hand, without an agent:

```sh
xware-mcp call host_status
xware-mcp call screenshot '{"region":{"x":0,"y":0,"w":800,"h":400}}' --image shot.jpg
XWARE_SESSION=me xware-mcp call click '{"x":400,"y":300}'
```

## Security model

- The guest agent opens no port. It connects out to the hub and both sides prove they hold a per-VM token (HMAC challenge–response) before anything else is exchanged; the token itself is never sent.
- The hub accepts agent connections only from VMware's virtual networks, and sessions only through a `0600` Unix socket.
- Irreversible host actions (`vm_stop`, `snapshot_revert`, `snapshot_delete`) are written to a journal before they are sent and are never retried automatically.
- Passwords and PINs never pass through the model: `vm_login` reads the guest PIN or password from the credential store on the Mac and types only on evidence that the sign-in screen is showing (VMware reports it, the connected agent sees the lock screen, or the caller confirms after looking).
- A Windows user name and password that VMware rejects are not tried again until they change, so a status check that runs every 20 s cannot lock the account.
- A keyboard install serves the agent and its token once, from a random one-time address, to the guest's IP only. The token crosses the VM's virtual network unencrypted on that path, which is weaker than a `vmrun` copy: another guest on the same virtual network could read it.
- X Ware gives an agent the same reach a person at that keyboard has. Use a VM you can afford to lose, and take a snapshot first.

## Known limits

- The agent builds for x86-64 and for ARM64 Windows (`aarch64-pc-windows-gnullvm`, needs the llvm-mingw toolchain). On an ARM64 guest the native build captures a full frame in 6-18 ms and types at 17-31 ms per character; the x86-64 build also runs there under emulation, about three times slower.
- The agent runs as a normal user. While a window running as administrator is in front, Windows silently drops the agent's mouse and keyboard input; the tools detect this and return `input_blocked`. Such windows can still be seen (screenshot, OCR) and driven by keyboard from outside with `vm_key`, but not by mouse.
- `vm_key` / `vm_type` / `vm_login` send US-layout key codes. There is no mouse on that path.
- Signing in with a PIN has not been measured (the test guest uses a local account with a password). The keyboard install was measured on that guest: about 22 s, of which 17 s is typing the command. It fails if a non-English input method is active in the guest, because the typed letters come out wrong; the tool then reports that the guest never fetched the files.
- Recording uses a hardware H.264 encoder only if the guest has one; a VMware guest we measured had none, so encoding was software and dropped frames at 8 fps under emulation.
- Measured at 100%, 125%, 150% and 200% display scale, on one monitor. Not measured: several monitors, two Fusion VMs at once, macOS firewall on.
- `vmrun` takes passwords as command-line arguments and `vm_login` sends the password as individual key codes through `vmcli` arguments, so they are visible in `ps` on the Mac while a call runs.
- Linux guests: measured on Ubuntu 26.04 (GNOME Shell 50, Wayland, ARM64). The agent sends pointer, buttons, wheel and keys through GNOME's remote desktop D-Bus interface and captures the screen from its PipeWire stream through `gst-launch-1.0` (present on Ubuntu desktop; without it the Mac captures instead, about 0.3 s). Text with characters outside Latin-1 (Korean) is pasted through the clipboard (Ctrl+V; exact in a Firefox web field, where the input method's Unicode entry garbled one character) and the clipboard is put back; a terminal, which pastes with Ctrl+Shift+V, takes ASCII only. There is no accessibility tree: `scene` and `read_text` read the screen's text on the Mac with macOS Vision (Korean and English, about 0.3-0.7 s once warm, 15-20 s the first time after an install) and return numbered text targets; controls without text are not listed. The clipboard works (GNOME remote desktop session). No window list, `window_set`, `observe` or recording. The agent is installed by typing one command into a terminal (Ctrl+Alt+T, a few seconds) and needs no VMware Tools; installing with autostart also turns off that user's screen blanking and automatic lock. `vm_stop` soft asks GNOME to power off (a 60 s countdown). `vm_suspend` is refused: the measured guest did not come back from a suspend or from a snapshot taken while running. An older X11 backend exists and was measured only in a Docker container. Not measured: other desktops (KDE), other distributions, x86-64.
- The app bundle is signed with a Developer ID when one is configured; notarization needs an Apple notary profile (`XWARE_NOTARY_PROFILE`) and has not been run yet.
- `snapshot_create` and `snapshot_delete` were measured on an encrypted VM (through `vmcli`, because `vmrun snapshot` fails there). `snapshot_revert` has not been run.

## License

[MIT](LICENSE).
