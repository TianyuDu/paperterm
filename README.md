<p align="center">
<img src="docs/hero.webp" width="860" alt="PaperTerm: a terminal for the reMarkable Paper Pro, with the Type Folio as its keyboard. A shell session fills the tablet's screen in landscape, above a slim bar of keys.">
</p>

<p align="center">
<a href="#install"><img src="docs/nav-install.webp" height="52" alt="Install"></a>
<a href="#what-you-get"><img src="docs/nav-features.webp" height="52" alt="What you get"></a>
<a href="#using-it"><img src="docs/nav-using.webp" height="52" alt="Using it"></a>
<a href="#settings"><img src="docs/nav-settings.webp" height="52" alt="Settings"></a>
<a href="#building"><img src="docs/nav-building.webp" height="52" alt="Building"></a>
<a href="https://github.com/TianyuDu/paperterm/releases"><img src="docs/nav-releases.webp" height="52" alt="Releases"></a>
</p>

PaperTerm runs a shell on the tablet itself, as root, and draws it on e-ink,
refreshing only the characters that change. Opened with the tablet in the Type
Folio, it starts in landscape, 90 columns wide, ready to type. From there the
tablet's own `ssh` takes you to a bigger machine.

This is a fork of [PaperTerm](https://github.com/maximerivest/paperterm) by
Maxime Rivest. It adds the Type Folio, landscape, JetBrains Mono in five
sizes, a dark mode and an on-screen keyboard that folds away.

## What you get

<p align="center">
<img src="docs/card-folio.webp" width="412" alt="Type on the Type Folio. Shift, Caps Lock, Esc, Ctrl combinations, arrows and key repeat, as on a laptop. Keys reach the terminal only while it is the app in front, so nothing typed into a notebook lands in a shell."><img src="docs/card-landscape.webp" width="412" alt="Landscape from the first frame. PaperTerm follows the way the tablet is turned, and opens that way. In the Type Folio that is 90 columns by 31 rows at the default size."><br>
<img src="docs/card-eink.webp" width="412" alt="Made for e-ink. Only the cells that change are refreshed, so typing does not flash the page. Text is pure black and white, and coloured highlights become solid blocks, because the panel shows no colour at the speed typing needs."><img src="docs/card-sizes.webp" width="412" alt="Five sizes, light or dark. JetBrains Mono from 180 columns across down to 67, and a dark mode. Both are changed from the bar and remembered for the next start."><br>
<img src="docs/card-keyboard.webp" width="412" alt="A keyboard that folds away. The on-screen keyboard folds into a slim bar and gives its space to the terminal. With a Type Folio attached it starts out folded."><img src="docs/card-terminal.webp" width="412" alt="A real terminal underneath. Built on alacritty_terminal, the core of Alacritty, and known to programs as xterm-256color. Drag a finger to scroll back through 5000 lines.">
</p>

<p align="center">
<img src="docs/screens.webp" width="860" alt="Two more screens: the full on-screen keyboard below a shorter terminal, one tap on kbd away, and the same session in dark mode, white on black.">
</p>

<p align="center">
<img src="docs/sizes.webp" width="860" alt="One line of text in each of the five sizes, across the full width of the screen in landscape: 12x24 is 180 columns, 16x32 is 135, 20x40 is 108, 24x48 is 90 and 32x64 is 67.">
</p>

<sub>The terminal screens in these pictures are drawn by PaperTerm's own code
from a scripted session. The glass around them is decoration, and none of it
is a photograph of a tablet.</sub>

## Install

You need a reMarkable Paper Pro set up with
[remagic](https://github.com/maximerivest/remagic), which installs AppLoad.
Landscape needs AppLoad 0.6.0 or newer.

**1.** With the tablet connected, run this on a computer:

```sh
remagic -catalog https://raw.githubusercontent.com/TianyuDu/paperterm/master/catalog.json install paperterm
```

**2.** On the tablet, open AppLoad, tap Reload and open PaperTerm.

To leave, run `exit` or use AppLoad's close gesture at the top centre of the
screen.

The same build is on the
[releases page](https://github.com/TianyuDu/paperterm/releases) as a zip:
unzip it into a folder named `paperterm` and run `remagic install ./paperterm`.

> [!NOTE]
> The remagic Store on the tablet, and `remagic install paperterm` without
> `-catalog`, install the original PaperTerm instead, in place of this one.

## Using it

### The bar and the on-screen keyboard

Tap `kbd`, the bottom-right key, to fold the on-screen keyboard into a slim
bar and give its space to the terminal. Tap `kbd` again, in the same corner,
to bring it back.

| On the bar | What it does |
|---|---|
| `A-` `A+` | Step through the five sizes. At the ends they read `min` and `max`. |
| `dark` / `light` | Switch the whole screen between black on white and white on black. |
| `pgup` `pgdn` | Page Up and Page Down, for the program you are in. |
| `rfsh` | Refresh the whole e-ink panel, for when traces of old text linger. |
| `kbd` | Bring the on-screen keyboard back. |

`pgup`, `pgdn`, `rfsh` and `kbd` sit in the same places on the full keyboard.
There, `shift`, `ctrl` and `alt` apply to the next key when tapped once, lock
when tapped twice and let go on the third tap.

Drag a finger up or down over the terminal to scroll through the last 5000
lines. Typing brings you back to the bottom.

The size and the dark mode are remembered for the next start, in
`~/.config/paperterm/state`. This is how much fits at each size, in columns
by rows with the keyboard folded:

| Size | Landscape | Portrait |
|---|---|---|
| `12x24` | 180 × 63 | 135 × 86 |
| `16x32` | 135 × 47 | 101 × 64 |
| `20x40` | 108 × 38 | 81 × 51 |
| `24x48`, the default | 90 × 31 | 67 × 43 |
| `32x64` | 67 × 23 | 50 × 32 |

### The Type Folio

The Type Folio works as a keyboard does on a computer, with the US layout:
PaperTerm reads its keys itself, so Esc, Ctrl combinations and key repeat all
behave. With it attached when PaperTerm starts, the on-screen keyboard starts
folded; `kbd` brings it back.

The Type Folio lacks a few keys a shell needs, so these stand in for them:

| Keys | What you get |
|---|---|
| <kbd>Shift</kbd> + <kbd>Esc</kbd> | `~` |
| <kbd>Right Alt</kbd> + <kbd>Esc</kbd> | `` ` `` |
| The two keys right of <kbd>P</kbd> | `[` and `]`, or `{` and `}` with <kbd>Shift</kbd> |
| <kbd>Shift</kbd> + <kbd>Backspace</kbd> | Delete forward |
| <kbd>Shift</kbd> + <kbd>Tab</kbd> | Back-tab |
| <kbd>Right Alt</kbd> + <kbd>↑</kbd> or <kbd>↓</kbd> | Page Up, Page Down |
| <kbd>Right Alt</kbd> + <kbd>←</kbd> or <kbd>→</kbd> | Home, End |

The keyboard still belongs to the tablet: a key reaches the shell only once
AppLoad has confirmed that the PaperTerm window has the keyboard focus, so
nothing typed into a notebook ends up in a terminal left open behind it. While
you type here PaperTerm holds the keyboard for itself, so the tablet's own
shortcuts stay out of the way, and gives it back at the first touch of the
screen, pen or power button, or after ten seconds without a key. If typing
does nothing, tap the terminal once to give it the focus.

Any other keyboard the tablet recognises is read the same way, but only the
Type Folio has been tried.

### Orientation

PaperTerm follows the tablet: turn it to landscape and the terminal and
keyboard re-lay-out to fill the screen (running programs get a `SIGWINCH`).
It also starts out the way the tablet is turned, so in the Type Folio it
opens in landscape straight away.
This relies on `"supportsRotation": true` in `external.manifest.json`, which
makes AppLoad report rotation and leave the rotating to us.

If AppLoad does not report rotation on your firmware, pin landscape instead:
remove `supportsRotation` from the manifest and set
`"PAPERTERM_ORIENTATION": "landscape"` in its `environment`. PaperTerm then
asks AppLoad for a 2160x1620 framebuffer and no longer rotates. Do not combine
the two settings.

### Colours

The Paper Pro's panel is a colour one, but in the fast refresh mode PaperTerm
uses for typing it shows no colour: every colour comes out as an unsteady
grey, as light as the colour is bright, so cyan or green text all but
disappears. So PaperTerm draws in black and white only. Text of any colour is
full-contrast ink on the page; a coloured or strongly contrasting background
becomes a solid block with reversed text, so highlights and bars still stand
out. Set `"PAPERTERM_COLORS": "exact"` to get the colours programs ask for
instead.

## Settings

Settings go in the `environment` block of `external.manifest.json`, which is
installed in `/home/root/xovi/exthome/appload/paperterm/`:

```json
"environment": {
  "RUST_BACKTRACE": "1",
  "PAPERTERM_FONT": "20x40"
}
```

AppLoad reads the manifest when it starts, so after a change tap its Reload
button and open PaperTerm again.

| Setting | Value | What it does |
|---|---|---|
| `PAPERTERM_FONT` | `12x24`, `16x32`, `20x40`, `24x48` or `32x64` | The size to start in, until one has been chosen with `A-` and `A+`. The default is `24x48`. |
| `PAPERTERM_TYPEFACE` | `spleen` | Use [Spleen](https://github.com/fcambus/spleen) throughout in place of JetBrains Mono. |
| `PAPERTERM_COLORS` | `exact` | Draw the colours programs ask for. See [Colours](#colours). |
| `PAPERTERM_KEYBOARD` | `shared` or `off` | `shared` never holds the keyboard for PaperTerm alone; `off` ignores physical keyboards. See [The Type Folio](#the-type-folio). |
| `PAPERTERM_ORIENTATION` | `landscape` | Pin landscape. See [Orientation](#orientation). |
| `PAPERTERM_SHELL` | A path | The shell to run. The default is `/usr/bin/bash`. |

## Status

This fork was developed and is used on a Paper Pro with firmware 3.30 and
AppLoad 0.6.0, with the Type Folio.

Tried by hand on the tablet: letters and symbols, Shift and Caps Lock, Esc,
Enter, Backspace, arrows, Ctrl+C, key repeat, typing into a notebook with
PaperTerm open behind it, and starting in landscape with the keyboard folded.

Not yet tried by hand: Alt and Right Alt combinations, Shift+Tab, detaching
the Type Folio while PaperTerm is open, and sleep and wake with it open.

## How it works

Built on `alacritty_terminal` (alacritty's headless core: VTE parsing, PTY,
grid, damage tracking) with a custom e-ink renderer speaking the qtfb
shared-memory framebuffer protocol, packaged as an AppLoad (xovi) app.

```
 shell (bash/ash)
   │ pty
   ▼
 alacritty_terminal::Term        ← full xterm/VTE state machine + damage tracking
   │ damaged cells only
   ▼
 renderer (embedded PSF2 bitmap font, no AA)
   │ pixel writes
   ▼
 qtfb shared-memory framebuffer  ← UPDATE_PARTIAL(x, y, w, h) per damage rect
   │ unix SEQPACKET /tmp/qtfb.sock
   ▼
 AppLoad/xochitl compositor → e-ink panel (only touched pixels refresh)
```

Touch and pen input arrives over the same qtfb channel; the OSK is drawn by us
and partial-updated so typing never flashes the screen. Physical keyboards are
read from the kernel's input devices instead: see
[The Type Folio](#the-type-folio).

### Fonts

The typeface is [JetBrains Mono](https://github.com/JetBrains/JetBrainsMono)
Medium. The panel is drawn in pure black and white, so `tools/ttf2psf.py`
rasterizes it without smoothing into one bitmap font per cell size
(`fonts/jetbrains-mono-*.psfu`). To regenerate one, with Pillow and fontTools
installed:

```sh
tools/ttf2psf.py JetBrainsMonoNL-Medium.ttf fonts/spleen-16x32.psfu 24x48 fonts/jetbrains-mono-24x48.psfu
```

Box drawing and the symbols JetBrains Mono lacks come from
[Spleen](https://github.com/fcambus/spleen), the second argument: its own
12x24, 16x32 and 32x64 for those sizes, and 16x32 stretched for 20x40 and
24x48.

## Building

Install an aarch64 GNU cross-toolchain, then build and stage the AppLoad bundle:

```sh
./build.sh
```

On macOS, [cargo-zigbuild](https://github.com/rust-cross/cargo-zigbuild) does
the job of the cross-toolchain (`brew install rustup cargo-zigbuild`, then
`rustup target add aarch64-unknown-linux-gnu`); `build.sh` uses it when it is
installed. The script also keeps the folder names of the machine it runs on
out of the program.

The device uses glibc 2.39. The staged app is written to `dist/paperterm/` and
can be installed locally with `remagic install ./dist/paperterm`, or by copying
it to the tablet over USB and restarting PaperTerm:

```sh
scp -r dist/paperterm root@10.11.99.1:/home/root/xovi/exthome/appload/
```

AppLoad reads the manifest when it starts, so a changed
`external.manifest.json` also needs AppLoad's reload button.

`cargo test` runs the tests on the computer you build on. One of them draws
the terminal screens in the pictures on this page. `tools/readme-pictures.sh`
has Chrome set them in glass, as laid out in `tools/readme-pictures.html`, and
saves the pictures into `docs/`.

## Credits and licence

PaperTerm is by [Maxime Rivest](https://github.com/maximerivest), and is part
of the **[remagic](https://github.com/maximerivest/remagic)** family of tools
for the reMarkable Paper Pro:

- **[remagic](https://github.com/maximerivest/remagic)**: the one-command
  installer, from developer mode to AppLoad to your apps.
- **[riddle](https://github.com/maximerivest/riddle)**: an enchanted diary
  that writes back.
- **[paperterm](https://github.com/maximerivest/paperterm)**: the original of
  this terminal.
- **[quill](https://github.com/maximerivest/quill)**: the takeover display
  host for instant-ink apps.

It stands on [alacritty_terminal](https://github.com/alacritty/alacritty),
on [AppLoad](https://github.com/asivery/rm-appload) and
[xovi](https://github.com/asivery/xovi) by asivery, and on the
[JetBrains Mono](https://github.com/JetBrains/JetBrainsMono) and
[Spleen](https://github.com/fcambus/spleen) typefaces.

The code is under the [MIT licence](LICENSE). The fonts keep their own:
[JetBrains Mono](fonts/LICENSE.jetbrains-mono) the SIL Open Font License 1.1,
[Spleen](fonts/LICENSE.spleen) the BSD 2-Clause.
