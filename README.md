# rayui

Gizlet-style user interfaces for Rust and [raylib](https://www.raylib.com/). Apps describe their screens declaratively, and rayui lays them out, moves the focus, draws them and turns the controls into messages. The same app runs on a Gizlet OS handheld, a desktop window and a browser.

- **Gamepad first, pointer ready.** Components see semantic actions (`Move`, `Activate`, `Back`, `Adjust`, `Page`) and pointer events (`Down`, `Move`, `Up` with an id), never buttons. Which key or controller button is which Gizlet button comes from [gizlet-device-input](https://github.com/gizlet/device-input): the player's mapping from the Launcher (`GIZLET_INPUT_CONFIG`) or gizlet.io, the defaults, and the A/B swap Gizlet OS asks for (`GIZLET_SWAP_AB=1`). The mouse works today, and touch screens can be added later as more pointers.
- **One layout for every screen.** Everything is laid out in logical units: the screen's short side is 720 units and its long side at least 960. A 640×480 handheld, a 1280×720 window, a portrait panel and a 4K monitor all get the same layout at their own scale.
- **The launcher's look.** Colors, type, shapes, the focus ring and its pulse, the hint bar and the interface sounds come from Gizlet OS's launcher. The design tokens follow Material's: color roles, a type scale, shape and elevation levels, state layers, motion, and a `compact` (gamepad) and `comfortable` (touch) density. Focus uses its own high-contrast role family (`focus`, `focus_bright`, `focus_halo`, `focus_keyline`, `on_focus`, `focus_text` — sun yellow `#ffd23a` with a `#1a1d23` outer keyline on light themes), separated from `primary` so a focused primary button, switch, chip, or key never blends into its own accent fill. Light-theme text and semantic roles are calibrated for small handheld screens (`>= 4.5:1` for neutral/focus text on `background_bottom` and semantic roles on `surface`).
- **Quiet when still.** Once input stops and animations settle, rayui stops redrawing and only polls the controls. This matters on the software-rendered handhelds.

Try the [gallery](https://rayui.gizlet.io/) in a browser. It is also published in the Gizlet Store as [rayui gallery](https://github.com/gizlet/rayui-gallery).

## Using it

rayui is not on crates.io. Depend on a release tag:

```toml
[dependencies]
rayui = { git = "https://github.com/gizlet/rayui", tag = "v0.14.0" }

[features]
# Link Gizlet runtime 1's libraylib.so and read the handheld's controls from evdev.
gizlet-os = ["rayui/gizlet-os"]
```

```rust
use rayui::prelude::*;

#[derive(Default)]
struct Counter {
    n: i32,
}

#[derive(Clone)]
enum Msg {
    Add(i32),
}

impl App for Counter {
    type Msg = Msg;

    fn view(&self) -> Element<Msg> {
        page("Counter")
            .body(
                column([
                    text(self.n.to_string()).style(Type::Display),
                    row([button("-1").on_press(Msg::Add(-1)), button("+1").on_press(Msg::Add(1))]).gap(16.0),
                ])
                .gap(24.0)
                .center()
                .fill(),
            )
            .into()
    }

    fn update(&mut self, msg: Msg, _cx: &mut Cx) {
        match msg {
            Msg::Add(d) => self.n += d,
        }
    }
}

fn main() {
    rayui::run(Counter::default());
}
```

[`examples/gallery`](examples/gallery/main.rs) uses every component.

### Fonts

On Gizlet OS, rayui uses `GizletSans-Regular.ttf` and `GizletSans-Bold.ttf` from the Runtime directory named by `GIZLET_FONT_DIR`. Existing components pick them up automatically. Bold also supplies the display weight. Text in Gizlet Sans is centered 0.375 em above the baseline, where its capitals and Han characters sit together; the bundled faces center on their capitals. If the directory is unset or the font pair cannot be loaded, rayui keeps using Inter, Space Grotesk, and Droid Sans Fallback. The web always uses these bundled faces.

Self-drawn Rust + raylib apps can reuse the same text path with [`Fonts::new`](src/platform/fonts.rs) and [`Painter::new`](src/paint.rs) after opening a raylib window. Seed `Fonts` with known labels, call `painter.fonts.ensure()` for new text before `painter.begin_frame()`, then use `painter.measure()`, `painter.text()` or `painter.text_center()` with `Weight::Regular` or `Weight::Bold`. `painter.wrap()` uses the same face for line widths. Call `painter.resize()` after window changes, and drop the painter before closing the window.

Gizlet Sans also carries [Phosphor](https://phosphoricons.com/)'s icons at the codepoints the Runtime lists in `phosphor-icons.json`. When `painter.fonts.has_phosphor()` is true, `painter.phosphor(glyph, cx, cy, size, weight, color)` draws one centered on a point; otherwise draw one of rayui's vector [`icons`](src/icons.rs) instead. The bundled fonts have no icons.

### Zoom

`App::zoom` (or `Painter::zoom` followed by `painter.resize()`) draws everything larger: at 1.2 the screen holds a sixth fewer logical units, as in Gizlet OS's Comfort layout. The on-screen keyboard shortens its keys when the screen is too short for it. The Gallery's Settings tab switches between 100%, 120% and 140%.

### Frosted glass

Self-drawn apps can put bars, panels and dialogs on frosted glass that shows the page under them, blurred. Before `BeginDrawing()`, and after painting any off-screen pictures the page uses, paint the page with `painter.paint_backdrop(sig, |p| …)`, or between `painter.begin_backdrop(sig)` and `painter.end_backdrop()` when the code that draws it needs the painter from your own struct. rayui paints it into a picture the size of the screen, shrinks that to a quarter and blurs it, all before the frame starts, so a tile-based GPU like the handhelds' Mali never switches render targets mid-frame. In the frame, `painter.backdrop(blur, veil)` lays the page down in one opaque pass, from sharp (`blur` 0) to frosted (1), under `veil` as much as its alpha says (black to darken it in a dark theme, white to lighten it in a light one), in place of drawing it; then `painter.frosted(x, y, w, h, radius, tint)` puts the blurred page under each bar or panel with `tint` over it. Pass the same `sig` while the page stays the same, and neither the page nor its blur is painted again. Where the GPU has no shaders, the page shows sharp and the glass is its tint.

### Sounds

The interface sounds are synthesized when the audio device first opens, so apps ship no sound files: warm mid-range felt-mallet marimbas, wooden taps, rounded bubbles and tactile button thocks in one pentatonic scale, in stereo, each voice placed left or right in a small wooden room. The runtime plays `Sfx::Move` as the focus moves, `Confirm` and `Back`, `On` and `Off` as a switch or check box is pressed, `Tab` on L and R, and `Edge` when nothing more is that way. Self-drawn apps play any of them, `Open`, `Close` and `Launch` too, with `Player::play`, or with `Player::play_at` to pan them from -1 (left) to 1 (right), so a sound comes from where the focus is. They can also override individual interface cues with `.wav`, `.ogg`, or `.mp3` bytes via `Player::set_sfx_override` / `Player::clear_sfx_override` (falling back to the built-in synthesizer on unreadable, oversized, or long clips), and stream one looping background music track from memory (`Player::play_music`) or a multi-track playlist with fallback (`Player::play_music_playlist`, supporting in-memory or lazily read file tracks) on the same audio device and worker thread with `Player::set_music_volume` and `Player::stop_music`; on the web, call `Player::unlock` inside a user gesture handler so the device opens synchronously and stays open while `Player::tick` keeps any active stream fed. `cargo run --example sounds -- DIR` writes the interface sounds as WAV files.

### Raw controls

Programs that map buttons themselves, such as a launcher or a button test, can call [`Controls::read_raw`](src/platform/input.rs) instead of `read`. It returns the Gizlet buttons the controllers and the keyboard hold, through the mapping, and typed text, before auto-repeat. Buttons the system already handles for every app, such as Gizlet OS's volume keys on `/dev/input/gizlet-volume-keys`, come apart in `RawInput::system`, so they can be shown without acting on them twice.

`Controls` also exposes device feedback from `gizlet-device-input` (`capabilities`, `rumble`, `stop_rumble`, `set_led`, `set_led_zone`, and `clear_leds`, alongside re-exported `Capabilities`, `LedPosition`, and `LedZone`). Programs that drive [`sound::Player`](src/platform/sound.rs) directly, such as an audio test, can call `Player::set_paused(true)` to close raylib's audio device before returning and `set_paused(false)` to let future sounds reopen it on demand.

### Background audio

An app that declares `background = ["audio"]` in its `gizlet.toml` can go home from Gizlet OS's FN menu and keep playing. The system shows what it plays in the FN menu and on the home screen's Now Playing page, and sends back the commands the player picks there. [`media::Session`](src/media.rs) reports what plays, and `poll` returns those commands; call it every frame, from `App::tick` in a rayui app, as the loop keeps running in the background.

```rust
use rayui::media::{Action, Command, Info, Item, Session, State};

// Does nothing when not on Gizlet OS.
let mut media = Session::new();
media.set_actions(Action::PLAY | Action::PAUSE | Action::NEXT | Action::PREVIOUS | Action::SKIP_TO | Action::STOP);
media.set_info(&Info {
    title: "City Night Run Radio",
    artist: Some("Lofi · 24 hours"),
    art: Some(cover_path), // PNG or JPEG
    duration: Some(0.0),   // live: no progress bar; None when unknown
    ..Info::default()
});
// Optional: the list on the right of the Now Playing page.
media.set_list("Stations", stations.iter().map(|s| Item::new(&s.name, Some(s.genre.as_str()))));
media.set_current(Some(radio.index()));
media.set_state(State::Playing, None);

// Every frame:
while let Some(command) = media.poll() {
    match command {
        Command::Play => radio.play(),
        Command::Pause => radio.pause(),
        Command::Next => radio.next_station(),
        Command::Previous => radio.previous_station(),
        Command::SkipTo(index) => radio.tune(index),
        Command::Stop => radio.stop(),
        Command::Seek(_) => {}
    }
    media.set_current(Some(radio.index()));
    media.set_state(radio.state(), radio.position());
}

// A game: leave the music to the app playing in the background, keep the effects.
let bgm_on = !rayui::media::other_audio_playing();
```

Gizlet runtime 1's raylib provides the session (`gizlet_app.h`). rayui looks its functions up when first used instead of linking them, so the same program runs with any raylib: on desktops, in browsers and on older runtimes `media::available()` is false, the session does nothing, `poll` returns `None`, `other_audio_playing()` false and `music_volume()` 1.0. raylib does the rest for the app: it gives up the screen in the background, applies the music volume to its own sound and music, and reopens the audio device when the output changes. `ffi::IsWindowFocused()` is false while the FN menu is open, and `ffi::IsWindowHidden()` is true in the background.

## How it works

Each frame:

1. **View.** `App::view` builds an element tree from the app's state. Nothing is diffed or kept; the tree is rebuilt every frame, which costs little at handheld sizes.
2. **Layout.** Each element is measured, then placed: flex rows and columns that share free space by weight, grids of equal cells, stacks, and scrolling containers. The result is a flat list of rectangles.
3. **Input.** The focus moves to the nearest focusable element in the pressed direction, so pages need no focus order. A pointer acts on the topmost interactive element under it. Messages go to `App::update`, and the tree is built again when the state changes.
4. **Draw.** Each element is drawn in its states: hovered, focused, pressed or disabled. The focus ring shows only while the user drives the app with buttons; the mouse hides it, and the next button press shows it again.

What lasts between frames is kept by the runtime under each element's id: the focus, scroll positions and velocities, and animated values. An id comes from the element's place in the tree, or from `Element::key` when siblings can move. A page, dialog or keyboard remembers where its focus was and returns to it.

Hints are read from the handlers: the hint bar shows what the focused element and the elements around it do with each button, so it always matches what the buttons do.

| Module | Holds |
| --- | --- |
| [`app`](src/app.rs) | `App`, `run`, the frame loop on desktops, Gizlet OS and the web, and scripted input for screenshots |
| [`element`](src/element.rs) | `Element`, sizes, containers, handlers |
| [`widgets`](src/widgets/mod.rs) | Builders: `row`, `column`, `grid`, `stack`, `text`, `button`, `icon_button`, `list_row`, `switch`, `slider`, `progress`, `tile`, `chip`, `segmented`, `tabs`, `card`, `field`, `image`, `carousel` and more, with badges and radio rows; [`draw.rs`](src/widgets/draw.rs) draws them |
| [`shell`](src/shell.rs) | `page` (title, status, tabs, body, hint bar), `dialog`, `menu`, `picker`, `toast`, the `Nav` page stack, and the shell's strings in English and Chinese |
| [`images`](src/images.rs) | Pictures for `image` and tile covers: decoded off the main thread, fitted and scaled to the screen's pixels with rounded corners, drawn 1:1 |
| [`keyboard`](src/keyboard.rs) | The on-screen keyboard with built-in offline Chinese and Japanese input methods |
| [`ime`](src/ime.rs) | Offline Pinyin and Japanese romaji composition, candidate navigation and dictionary-provider API |
| [`layout`](src/layout.rs), [`focus`](src/focus.rs), [`runtime`](src/runtime.rs) | Layout, spatial focus navigation, hit testing, state kept between frames, hints |
| [`theme`](src/theme.rs) | Design tokens and the dark and light schemes |
| [`paint`](src/paint.rs), [`icons`](src/icons.rs) | Drawing in logical units with an optional zoom, text fitting and wrapping, clipping, vector icons and Gizlet Sans's Phosphor icons |
| [`media`](src/media.rs) | Media sessions for background audio on Gizlet OS: what plays, the system's commands, other apps' audio and the music volume |
| [`platform`](src/platform/mod.rs) | Controls (Gizlet buttons and device feedback from gizlet-device-input, the mouse), font atlases, interface sounds, the clock and battery |

## Offline input methods

`Keyboard::view` ships with built-in offline Chinese Pinyin (`拼音`) and Japanese romaji (`かな`) input methods powered by `rayui::ime` and the default `ime-bundled` feature. Any app using `Keyboard::new(title, text)` gets them automatically:

- **Select** (or clicking `ABC` / `拼音` / `かな`) cycles or picks the input mode.
- **L1 / R1** choose candidates; **L2 / R2** (or clicking `‹` / `›`) turn candidate pages.
- **Y**, **Space**, **Start**, or clicking a candidate commits it; **X** cancels the pending reading; **B** deletes a reading character before touching committed text.
- Password fields (`Keyboard::masked(true)`) and structured ASCII fields (`Keyboard::ime_enabled(false)`) stay literal and hide the switcher.

Apps that do not use the on-screen keyboard — or that supply their own generated tables — can disable the bundled dictionaries (~3.8 MiB) with `default-features = false`:

```toml
rayui = { git = "https://github.com/gizlet/rayui", tag = "v0.14.0", default-features = false }
```

Chinese Pinyin (`assets/ime/zh.bin`, `RYZH` v2, derived from `amzxyz/rime-wanxiang-data` under CC BY 4.0) supports full pinyin, syllable-initial abbreviations (such as `nh` → 你好 or `mnq` → 模拟器), prefix completion (such as `zhongg` → 中国), cost-ranked multi-syllable Viterbi segmentation (such as `woxiangwanyouxi` → 我想玩游戏), and an in-memory per-session recency boost (never persisted to disk). Legacy v1 custom tables remain supported alongside `RYZH` v2.

Self-drawn apps and custom layouts can also drive [`rayui::ime::Ime`](src/ime.rs) directly (with `Ime::bundled()` or custom [`Dictionaries`](src/ime.rs) built by [`build_ime.py`](build_ime.py)):

```rust
use rayui::ime::{Dictionaries, Ime, ImeAction};
use rayui::keyboard::{Keyboard, KeyboardMsg};

let dictionaries = Dictionaries::new(pinyin_bytes, japanese_bytes);
let mut keyboard = Keyboard::new("Name", "").with_ime(Ime::new(dictionaries));
keyboard.update(KeyboardMsg::Ime(ImeAction::CycleLanguage));
```

## Running the gallery

```sh
cargo run --example gallery
```

Keys are Gizlet's defaults: arrows or W A S D move, Space, Enter or K selects, Backspace or J goes back, Q and E switch tabs, I is X, U is Y, O is Select and P is Start. Escape, Tab and the modifier keys are left to the browser and the system. A gamepad and the mouse work too; in a browser the page reads them with gizlet.io's input module.

The Tokens tab starts with regular and bold mixed-language text, a narrow wrapping sample, and a bilingual button, and ends with the vector icons and a row of Phosphor icons. To compare the faces on desktop, run the gallery with `GIZLET_FONT_DIR` set to a directory containing the Runtime font pair, then run it again with that variable unset; the Phosphor row needs the Runtime fonts.

| Variable | Effect |
| --- | --- |
| `RAYUI_WINDOW=640x480` | Window size (`GIZLET_WINDOW` too); 1280x720 by default |
| `GIZLET_FULLSCREEN=1` | Borderless full screen |
| `GIZLET_SWAP_AB=1` | Swap A and B on controllers, unless `GIZLET_INPUT_CONFIG` gives a mapping |
| `GIZLET_INPUT_CONFIG` | The player's key and controller mapping from a Launcher ([format](https://github.com/gizlet/device-input#the-configuration-file)) |
| `GIZLET_LANG=zh-CN` | The shell's language |
| `GIZLET_FONT_DIR` | Runtime font directory, set automatically by Gizlet OS |
| `RAYUI_SCRIPT=down,a,shot:out.png,quit` | Scripted input: actions, `wait:N` frames, `shot:PATH` and `quit` |

## Building

| Target | Command |
| --- | --- |
| Desktop | `cargo build` (raylib-sys builds raylib; on Linux it needs the X11 and GL development packages) |
| Gizlet OS | `GIZLET_RAYLIB_LIB=<dir with libraylib.so> cargo build --release --target aarch64-unknown-linux-gnu --features gizlet-os`. [rayui-gallery](https://github.com/gizlet/rayui-gallery) shows the full packaging. |
| Web | `scripts/web.sh` builds the gallery with emscripten into `web/dist`, with the page and the components' pictures |
| Component pictures | `scripts/specimens.sh` renders each component with [`examples/specimens`](examples/specimens/main.rs) into `web/components/` for rayui.gizlet.io; it needs a desktop with a display and ImageMagick. Run it, and commit the pictures, when a component's look changes. |

`cargo test` runs the layout, focus, hit testing, input and runtime tests without a window.

## License

MIT. The fonts in [`fonts/`](fonts) are Inter and Space Grotesk (SIL Open Font License) and Droid Sans Fallback (Apache 2.0); their licenses are beside them. Apps that ship rayui ship these fonts.
