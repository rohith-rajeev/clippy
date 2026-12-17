<p align="center">
  <img src="assets/logo.svg" width="112" alt="Clippy logo">
</p>

<h1 align="center">Clippy</h1>
<p align="center"><b>Clipboard history at the speed of thought.</b><br>
A tiny, native clipboard manager for Linux, macOS and Windows: one hotkey, type, Enter.</p>

<p align="center"><img src="assets/screenshot.png" width="620" alt="Clippy picker"></p>

https://github.com/user-attachments/assets/119ddfd6-7875-4dd4-b432-b02ea0285f5b

---

## Why

Linux and macOS have either nothing or apps that are much more than you need,
and Windows' <kbd>Win</kbd>+<kbd>V</kbd> forgets files, can't search and has no
clip wheel. Clippy does one job, the same way on all three: it remembers what
you copy and pastes any of it back in a few keystrokes.

| | |
|---|---|
| **Light** | The background daemon has no GUI and uses about 4–5 MB of RAM. It does no polling on Linux, because X11/XWayland notifies it of clipboard changes. |
| **Fast** | The picker starts in about 130 ms and closes completely when you're done, so it uses no memory while hidden. |
| **Keyboard first** | Hotkey, type to filter, <kbd>Enter</kbd> pastes into the app you were in. <kbd>Alt</kbd>+<kbd>1–9</kbd> pastes item 1–9 directly. |
| **Developer friendly** | Monospace previews, multi-line aware, `clippy list \| fzf`, and secrets from password managers are never stored. |
| **Private** | History lives in one `0600` file on your machine. There is no network access. |

## Install

Current version: **1.4.3**. Every download is on the
[releases page](https://github.com/rohith-rajeev/clippy/releases/latest).

### Any Linux or Mac: one line

```sh
curl -fsSL https://raw.githubusercontent.com/rohith-rajeev/clippy/main/install.sh | sh
```

This picks the right build for your machine (Linux x86_64 / arm64, macOS Intel /
Apple Silicon) and sets up autostart, the app icon, the launcher entry and the
hotkeys. On Linux it puts `clippy` in `~/.local/bin` (no root needed). On macOS it
installs **Clippy.app** in Applications, opens it (no security prompts: the
installer clears the download flag for you) and links the `clippy` command to it.
Clippy is a regular app: it has a Dock / taskbar icon while open, so you can pin
it (on a Mac: right-click its Dock icon → Options → Keep in Dock).

### Windows

1. Download [Clippy-Setup.exe](https://github.com/rohith-rajeev/clippy/releases/latest/download/Clippy-Setup.exe)
   and run it. It installs for your user only (no admin prompt), starts Clippy
   at login, adds it to the Start menu and sets up the hotkeys.
2. Clippy isn't code-signed yet, so Windows SmartScreen may say *"Windows protected
   your PC"*: click **More info → Run anyway**.

Prefer no installer? [clippy-windows-x86_64.exe](https://github.com/rohith-rajeev/clippy/releases/latest/download/clippy-windows-x86_64.exe)
is the same program as a single file: put it anywhere and run it, and it sets
itself up the same way. Windows 10 (1809) or newer; on ARM PCs it runs through
Windows' x64 emulation. Uninstall from *Settings → Apps* (or `clippy uninstall`
for the single file); your history is kept.

### Ubuntu, Debian, Mint, Pop!_OS (.deb)

```sh
# x86_64 (use clippy_arm64.deb on ARM)
wget https://github.com/rohith-rajeev/clippy/releases/latest/download/clippy_amd64.deb
sudo apt install ./clippy_amd64.deb
```

Then open **Clippy** from your app menu once: it sets up autostart and hotkeys
for your user. The package also enables auto-paste on Wayland (uinput access).

### Any Linux distro (AppImage)

```sh
wget https://github.com/rohith-rajeev/clippy/releases/latest/download/Clippy-x86_64.AppImage
chmod +x Clippy-x86_64.AppImage
./Clippy-x86_64.AppImage      # first run sets up autostart, launcher and hotkeys
```

Use `Clippy-aarch64.AppImage` on ARM. Keep the AppImage where it is (for example
`~/Applications`); if you move it, run it once again from its new place.

### macOS (.dmg)

1. Download [Clippy-macos.dmg](https://github.com/rohith-rajeev/clippy/releases/latest/download/Clippy-macos.dmg)
   (one universal build for Intel and Apple Silicon).
2. Open it and drag **Clippy** to **Applications**.
3. A browser-downloaded app that Apple hasn't notarized needs one extra step the first
   time: try to open Clippy, then *System Settings → Privacy & Security → Open Anyway*
   (or run `xattr -dr com.apple.quarantine /Applications/Clippy.app`). The
   [one-line install](#any-linux-or-mac-one-line) above skips this entirely.
4. Allow Clippy in *System Settings → Privacy & Security → Accessibility* so it can paste for you.

### From source

```sh
git clone https://github.com/rohith-rajeev/clippy && cd clippy
./install.sh          # builds with cargo, copies to ~/.local/bin, runs `clippy install`
```

`clippy install` sets up autostart at login, the app icon and launcher entry, and the hotkey.
`clippy uninstall` reverses it. Your history is kept. To remove a package
install: `sudo apt remove clippy`, delete the AppImage, or drag Clippy.app to the Bin.

### Updates

When you open Clippy it checks GitHub for a new version in the background (at
most every few hours). If there is one, a bar at the top offers **Upgrade**,
**Later** or **Skip**. Upgrade downloads the new version, checks its checksum and
installs it the same way you installed Clippy: the AppImage replaces itself,
the .deb asks for your password, the macOS app swaps itself in place, and on
Windows the new clippy.exe takes the old one's place.

You can also check from *Settings → Updates*, turn automatic checks off there
(`check_updates = false`), or use the terminal:

```sh
clippy version
clippy update         # check, then ask before upgrading
```

### Default hotkey

| Platform | Hotkey | How |
|---|---|---|
| Linux, GNOME (Wayland or X11) | <kbd>Super</kbd>+<kbd>Shift</kbd>+<kbd>V</kbd> | registered as a GNOME custom shortcut |
| Linux, other X11 desktops | <kbd>Super</kbd>+<kbd>Shift</kbd>+<kbd>V</kbd> | grabbed by the daemon |
| Linux, KDE / sway / Hyprland (Wayland) | your choice | bind `clippy show` in your compositor settings |
| macOS | <kbd>⌘</kbd>+<kbd>⇧</kbd>+<kbd>V</kbd> | grabbed by the daemon |
| Windows | <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>V</kbd> | grabbed by the daemon (<kbd>Win</kbd>+<kbd>V</kbd> belongs to Windows) |

The clip wheel is <kbd>Alt</kbd>+<kbd>`</kbd> everywhere (<kbd>⌥</kbd>+<kbd>`</kbd> on a Mac).

### Auto-paste permissions

After you pick an item, Clippy puts it on the clipboard **and** presses paste for you:

- **macOS:** allow the `clippy` binary in *System Settings → Privacy & Security → Accessibility*.
- **Linux, Wayland:** Clippy uses a virtual keyboard (`/dev/uinput`). If you don't have access:
  ```sh
  echo 'KERNEL=="uinput", TAG+="uaccess"' | sudo tee /etc/udev/rules.d/60-clippy-uinput.rules
  sudo udevadm control --reload && sudo udevadm trigger /dev/uinput
  ```
- **Linux, X11:** works out of the box (XTest).
- **Windows:** works out of the box (pastes with <kbd>Ctrl</kbd>+<kbd>V</kbd>).

On Linux Clippy pastes with <kbd>Shift</kbd>+<kbd>Insert</kbd> and fills both the
clipboard and the primary selection. That one keystroke pastes correctly in
terminals and GUI apps alike. You can change it with `paste_keys`.

## The clip wheel

<p align="center"><img src="assets/screenshot-wheel.png" width="360" alt="Clippy clip wheel"></p>

Like switching weapons mid-game: **hold <kbd>Alt</kbd>, tap <kbd>`</kbd>** and a
ring of your latest clips (10 by default, up to 20 – you choose in Settings) pops out at the mouse cursor.

- **Scroll** (or point at a slice) to choose. Each step plays a soft pulse
  whose pitch rises around the ring, so you can hear where you are.
- **Release <kbd>Alt</kbd>** (<kbd>⌥ Option</kbd> on a Mac) and the clip is pasted where you were typing.
- **Right-click a slice** to delete that clip. A trash badge pops up while
  you hold the button; release over the slice to delete it, or move off the
  ring first to keep it.
- **Middle-click the Clippy logo** to paste *all* the clips on the wheel at
  once, in the order you copied them, separated by your **paste-all
  separator** (Settings → Paste all: new line, blank line, tab, space, comma,
  comma + space, or anything you type, with `\n`, `\t`, `\s` escapes).
  Collect bits from here and there, then drop them all in one go.
- **Right-click the Clippy logo** in the middle to clear the whole history
  (starred clips stay). Same deal: release on the logo to clear, move off to keep.
- <kbd>Esc</kbd> (even while still holding <kbd>Alt</kbd>) closes the wheel without pasting.
  <kbd>1</kbd>–<kbd>0</kbd> pick directly.

The wheel opens on item 2, because item 1 is already on your clipboard. It
draws its first frame in about 60 ms, because it renders on the CPU straight
into a transparent window with no GPU startup. Change the shortcut or turn the
sound off in **Settings → Clip wheel**.

> GNOME uses Alt+` for "switch windows of an app"; Super+` does the same thing.
> `clippy install` moves only the Alt variant to Clippy, and `clippy uninstall` gives it back.
> On a Mac, ⌥ Option + ` is a dead key for typing accents (`à`); while Clippy
> runs, that combination opens the wheel. Pick another shortcut in Settings if you need it.

## Pinned mode: Clippy as a live reference

Click the **pin** in the Clippy header (or turn on *Pin window* in settings).
Clippy then:

- stays open and **on top** of your other windows, even when you click elsewhere,
- updates live as you copy things,
- **copies** an item to the clipboard when you click it (a teal "Copied" pill
  confirms it), so you can paste it with <kbd>Ctrl</kbd>+<kbd>V</kbd> wherever you're working.

Unpinned, Clippy behaves like a quick popup: pick an item and it's pasted into the app you came from.

> On GNOME Wayland, apps can't keep their own windows on top, so a pinned
> Clippy window runs through XWayland, where GNOME honours "always on top".
> This happens automatically.

## Themes

Click the **gear** in the Clippy header → *Appearance* and pick a theme. It
applies at once to this window and the clip wheel, and Clippy's icon follows it:
the logo in the app, the window's icon in the taskbar or Dock, the launcher
icon on Linux and the Start menu shortcut on Windows. (On macOS, Clippy.app's
own icon in Finder stays violet: changing it would break the app's signature.)

<p align="center"><img src="assets/screenshot-themes.png" width="560" alt="Clippy's theme picker"></p>

| Theme | |
|---|---|
| **Violet** | Clippy's own colours (the default) |
| **Graphite** | neutral dark grey with a calm blue: the professional one |
| **Midnight** | deep navy with cyan and mint |
| **Sage** | muted greens |
| **Ember** | warm charcoal with orange |
| **Paper** | light, clean, blue accents |
| **Monochrome** | black, white and greys only |
| **Mono Light** | the same, on white |

## Changing the hotkey

Click the **gear** in the Clippy header → *Global shortcut*. Toggle the
modifiers, click the key box and press a key, then **Save shortcut**. On GNOME
this updates the system shortcut. On X11 desktops, macOS and Windows, Clippy
re-registers the key itself.

## Picker keys

| Key | Action |
|---|---|
| type | filter (all words must match, case-insensitive) |
| <kbd>↑</kbd> <kbd>↓</kbd> / <kbd>Ctrl</kbd>+<kbd>N</kbd> <kbd>Ctrl</kbd>+<kbd>K</kbd> | move |
| <kbd>Enter</kbd> / click | paste into the previous app (pinned window: copy) |
| <kbd>Shift</kbd>+<kbd>Enter</kbd> | copy only |
| <kbd>Alt</kbd>+<kbd>1…9</kbd> | paste (pinned window: copy) item N instantly |
| <kbd>Ctrl</kbd>+<kbd>P</kbd> | star / unstar an item (starred items are never evicted) |
| <kbd>Ctrl</kbd>+<kbd>D</kbd> | delete item |
| <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>D</kbd> / 🗑 in the header | clear the history: asks first, keeps starred clips (or **Starred too** removes those as well) |
| <kbd>Tab</kbd> | show starred items only |
| <kbd>Esc</kbd>, ×, or the hotkey again | close |

Clicking outside Clippy doesn't close it. Drag the header to move the window.

## CLI

```sh
clippy list -n 20            # "<n>\t<preview>"
clippy get 3                 # full text of item 3 (images: the PNG path; files: their paths)
clippy copy 3 | pin 3 | unpin 3 | delete 3   # pin = star
clippy clear [--all]         # starred clips stay unless --all
clippy status | stop | restart
clippy version | update
clippy list | fzf | cut -f1 | xargs clippy get    # fuzzy-pick from a terminal
```

## Configuration

`~/.config/clippy/config` (Linux), `~/Library/Application Support/Clippy/config` (macOS)
or `%APPDATA%\Clippy\config` (Windows):

```ini
hotkey = super+shift+v        # macOS: cmd+shift+v, Windows: ctrl+alt+v (or set it in the app)
theme = violet                # graphite, midnight, sage, ember, paper, mono, mono-light (or pick in the app)
wheel_hotkey = alt+backquote  # clip wheel: hold Alt, tap `, scroll, release
wheel_sound = true            # soft tick while scrolling the wheel
wheel_items = 10            # how many latest clips the wheel shows: 3 to 20 (or use the slider in Settings)
bulk_delimiter = "\n"         # "paste all" separator: \n, \t, \s, or any text
always_on_top = false         # pinned window (or click the pin in the app)
max_items = 300               # pinned items don't count against this
auto_paste = true
paste_keys = shift+insert     # or ctrl+v (Windows default), ctrl+shift+v, cmd+v (macOS default)
paste_delay_ms = 120          # wait for focus to return before pasting
max_text_bytes = 2097152
images = true
ignore_secrets = true         # skip KeePassXC / 1Password / Bitwarden secrets
check_updates = true          # look for a new version when Clippy opens
```

Run `clippy restart` after editing. On GNOME, run `clippy install` again to apply a new hotkey.

## How it works

```
 hotkey ──► clippy show (picker, egui) ──local socket──► clippy daemon
                 │  exits after pick                       │ history.json (0600)
                 ▼                                         │ watcher: XFixes / NSPasteboard / clipboard sequence no.
          focus returns to your app  ◄── paste keystroke ──┘ paster: uinput / XTest / CGEvent / SendInput
```

- **Daemon** (`clippy daemon`): watches the clipboard, stores text and images,
  serves the picker and CLI over a local socket, owns the clipboard after you
  pick an item, and keeps the last clip alive when the app that copied it quits.
- **Real files:** copy files in your file manager and Clippy keeps a pointer
  to them (📎 tag in the wheel and picker), never a copy. Pasting one offers
  the actual file: chat apps and browsers attach it, the file manager pastes a
  copy, editors get the path. If the file is moved or deleted the clip is
  greyed out. File clips paste with Ctrl+V.
- **Storage:** long texts (over 4 KB) and images live in `/tmp/clippy-<uid>`
  (`%TEMP%\Clippy` on Windows), which the OS clears on reboot (and prunes after
  10 days unused; Clippy does this itself on Windows); their clips go with them. Only short clips and previews are kept in `history.json`.
- **Picker** (`clippy show`): a short-lived window. Running it as a separate
  process is what lets it take focus on Wayland, and it costs nothing while closed.
- **Clip wheel:** drawn on the CPU (no GPU start-up) into a transparent window
  at the cursor: an X11 window on Linux, a layered window on Windows, a
  borderless panel on macOS. The wheel reads whether Alt is still held straight
  from the keyboard, so letting go is caught even mid-animation.
- **Wayland:** Clippy uses XWayland's clipboard bridge (enabled by default on
  GNOME and KDE), so it works on compositors without the wlroots data-control
  protocol, such as GNOME.

## Brand

| | | |
|---|---|---|
| Violet `#7C5CFF` | primary, logo squircle | |
| Teal `#22D3C5` | accent, history card, selection | |
| Spark `#FFC53D` | pins, highlights | |
| Ink `#14122B` | background, clip | |

The mark is flat and 2D: the current clip (white) in front of your history
(teal). Rendering is defined in `src/brand.rs`, and `assets/logo.svg` mirrors
it. Export PNGs with `clippy logo <dir>`.

The wordmark is set in [Bricolage Grotesque](https://github.com/ateliertriay/bricolage)
SemiBold (SIL Open Font License, see `assets/fonts/OFL.txt`); Clippy bundles a
small Latin subset of it.

## Build from source

Rust 1.89+. Linux needs the usual X11/Wayland/GL development libraries, which
are present on any desktop install. macOS and Windows need nothing extra. One
binary, about 7.5 MB stripped.

```sh
cargo build --release
```

### Releasing

1. Bump `version` in `Cargo.toml` and commit.
2. Publish a GitHub release tagged `v<version>` (for example `v1.0.1`).
3. `.github/workflows/release.yml` builds and attaches every download:
   `clippy_amd64.deb`, `clippy_arm64.deb`, `Clippy-x86_64.AppImage`,
   `Clippy-aarch64.AppImage`, `Clippy-macos.dmg`, the bare binaries
   (`clippy-linux-*.tar.gz`, `clippy-macos-universal.tar.gz`), the Windows
   installer `Clippy-Setup.exe` and single-file `clippy-windows-x86_64.exe`, and `SHA256SUMS.txt`.
   Installed copies see the new version on their next check.

The update check and the download links need public releases. While this
repository is private, set the repository variable `RELEASES_REPO` to a public
repository (for example `rohith-rajeev/clippy-releases`) and the secret
`RELEASES_TOKEN` to a token that can write to it. Builds then check that
repository for updates, and each release's downloads are mirrored there.

## License

[MIT](LICENSE) © rohith-rajeev. The bundled Bricolage Grotesque font is under the
[SIL Open Font License 1.1](assets/fonts/OFL.txt).
