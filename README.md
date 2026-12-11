# paperterm

A terminal emulator for the reMarkable Paper Pro with **pixel-wise partial e-ink updates**.

Built on `alacritty_terminal` (alacritty's headless core: VTE parsing, PTY, grid,
damage tracking) with a custom e-ink renderer speaking the qtfb shared-memory
framebuffer protocol, packaged as an AppLoad (xovi) app.

## This fork

This is a fork of [PaperTerm](https://github.com/maximerivest/paperterm). It
adds:

- **The Type Folio.** The keyboard types into the terminal, with Shift and
  Caps Lock, Esc, Ctrl combinations, arrows and key repeat. Keys reach
  PaperTerm only while it is the app in front. See
  [Physical keyboards](#physical-keyboards).
- **Landscape.** The terminal follows the way the tablet is turned, and starts
  out that way. See [Orientation](#orientation).
- **Fonts and colours.** JetBrains Mono in five sizes, a dark mode, and
  black-and-white text that stays readable on e-ink. See [Font](#font) and
  [Colours](#colours).
- **A keyboard that gets out of the way.** The on-screen keyboard collapses
  into a slim bar, and starts hidden when a physical keyboard is attached. See
  [Hiding the keyboard](#hiding-the-keyboard).

It was developed on a Paper Pro with firmware 3.30 and AppLoad 0.6.0. To get
it, see [Install](#install); the builds are on the
[releases page](https://github.com/TianyuDu/paperterm/releases).

## Architecture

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
[Physical keyboards](#physical-keyboards).

## Install

This fork requires a reMarkable Paper Pro set up with
[remagic](https://github.com/maximerivest/remagic), which installs AppLoad
(0.6.0 or newer is needed for landscape). With the tablet connected, install
PaperTerm from a computer:

```sh
remagic -catalog https://raw.githubusercontent.com/TianyuDu/paperterm/master/catalog.json install paperterm
```

Then open AppLoad on the tablet, tap Reload and open PaperTerm. Run `exit` or
use AppLoad's top-center close gesture to leave. The app is installed at
`/home/root/xovi/exthome/appload/paperterm/`.

The same build is on the
[releases page](https://github.com/TianyuDu/paperterm/releases) as a zip:
unzip it into a folder named `paperterm` and run `remagic install ./paperterm`.

The remagic Store on the tablet, and `remagic install paperterm` without
`-catalog`, install the original PaperTerm instead, in place of this one.

## Hiding the keyboard

Tap `kbd` (bottom-right key) to collapse the on-screen keyboard into a slim
bar and give its space to the terminal; tap `kbd` again, in the same corner,
to bring it back. `pgup`, `pgdn` and `rfsh` stay where they are too. Useful
with a physical keyboard.

The bar also has `A-` and `A+`, which step the terminal through five
font sizes (12x24, 16x32, 20x40, 24x48, 32x64), and `dark` / `light`, which
switches the whole screen between black-on-white and white-on-black. Both are
remembered for the next start, in `~/.config/paperterm/state`; until a size
has been chosen, PaperTerm starts in the `PAPERTERM_FONT` size (default 24x48,
which gives 90 columns in landscape and 67 in portrait).

## Physical keyboards

The Type Folio works as a keyboard does on a computer, with the US layout:
PaperTerm reads its keys itself, so Esc, Ctrl combinations and auto-repeat
all behave. `Shift`+`Tab` is back-tab and `Shift`+`Backspace` deletes
forward. Right Alt with an arrow key gives `pgup`, `pgdn`, `home` and `end`.
The Type Folio has no key for `` ` `` and `~`: `Shift`+`Esc` types `~` and
Right Alt+`Esc` types `` ` ``. Its two keys right of `P` type `[` and `]`,
and `{` and `}` with `Shift`. Any other keyboard the tablet recognises is
read the same way, but only the Type Folio has been tried.

With a keyboard attached when PaperTerm starts, the on-screen keyboard starts
hidden; the `kbd` key brings it back.

The keyboard still belongs to the tablet: a key reaches the shell only once
AppLoad has confirmed that the PaperTerm window has the keyboard focus, so
nothing typed into a notebook ends up in a terminal left open behind it. While
you type here PaperTerm holds the keyboard for itself, so the tablet's own
shortcuts stay out of the way, and gives it back at the first touch of the
screen, pen or power button, or after ten seconds without a key. If typing
does nothing, tap the terminal once to give it the focus.

Set `"PAPERTERM_KEYBOARD": "shared"` in the manifest's `environment` to never
hold the keyboard, or `"off"` to ignore physical keyboards.

## Font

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
24x48. Set `"PAPERTERM_TYPEFACE": "spleen"` in the manifest's `environment`
for Spleen throughout.

## Colours

The Paper Pro's panel is a colour one, but in the fast refresh mode PaperTerm
uses for typing it shows no colour: every colour comes out as an unsteady
grey, as light as the colour is bright, so cyan or green text all but
disappears. So PaperTerm draws in black and white only. Text of any colour is
full-contrast ink on the page; a coloured or strongly contrasting background
becomes a solid block with reversed text, so highlights and bars still stand
out. Set `"PAPERTERM_COLORS": "exact"` in the manifest's `environment` to get
the colours programs ask for instead.

## Orientation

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

---

## The remagic family

Part of **[remagic](https://github.com/maximerivest/remagic)** — tools to make your
reMarkable Paper Pro magical:

- **[remagic](https://github.com/maximerivest/remagic)** — one-command installer:
  developer mode → AppLoad → your apps.
- **[riddle](https://github.com/maximerivest/riddle)** — an enchanted diary that
  writes back.
- **paperterm** — this terminal emulator.
- **[quill](https://github.com/maximerivest/quill)** — the takeover display host for
  instant-ink apps.
