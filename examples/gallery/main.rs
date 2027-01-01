//! rayui gallery: every component and design token, on six tabs, with the
//! theme, density and brand color switchable at run time. Drive it with a
//! gamepad, the keyboard (arrows, Enter, Escape, Q/E for tabs) or the mouse.

use rayui::prelude::*;
use std::collections::BTreeSet;

const TABS: [&str; 6] = ["Components", "Lists", "Tiles", "Shelf", "Tokens", "Settings"];

const ACCENTS: [(&str, u32); 5] =
    [("Gizlet blue", 0x34b6ff), ("Coral", 0xff6b5b), ("Mint", 0x3ddc97), ("Violet", 0x9b7bff), ("Amber", 0xffb020)];

const GAMES: [(&str, &str, u32, Icon); 8] = [
    ("Overeaten", "Arcade", 0xb04b43, Icon::Star),
    ("Rocket Snail", "Racing", 0x7b4dff, Icon::Bolt),
    ("Tile Garden", "Puzzle", 0x2f9e6e, Icon::Grid),
    ("Night Shift", "Adventure", 0x2c3e73, Icon::Moon),
    ("Sun Chaser", "Platformer", 0xe08a1e, Icon::Sun),
    ("Echo Radio", "Media", 0x1c8fb5, Icon::Speaker),
    ("Pocket Shell", "Developer", 0x3a3f4b, Icon::Terminal),
    ("World Clock", "Utility", 0x8a4fb0, Icon::Clock),
];

/// Covers for the first four games: abstract pictures made for the gallery.
const COVERS: [ImageSource; 4] = [
    ImageSource::bytes("overeaten", include_bytes!("art/overeaten.png")),
    ImageSource::bytes("rocket-snail", include_bytes!("art/rocket-snail.png")),
    ImageSource::bytes("tile-garden", include_bytes!("art/tile-garden.png")),
    ImageSource::bytes("night-shift", include_bytes!("art/night-shift.png")),
];

const KINDS: [&str; 5] = ["Arcade", "Racing", "Puzzle", "Adventure", "Platformer"];
const LAYOUTS: [&str; 3] = ["Grid", "List", "Compact"];
const LANGUAGES: [&str; 8] =
    ["English", "简体中文", "繁體中文", "日本語", "Deutsch", "Français", "Español", "Português"];
const QUALITIES: [&str; 3] = ["Battery saver", "Balanced", "Smooth"];
const ZOOMS: [(&str, f32); 3] = [("100%", 1.0), ("120%", 1.2), ("140%", 1.4)];

/// Phosphor icons from the Runtime's Gizlet Sans: game-controller,
/// squares-four, shopping-bag, gear-six, power and printer, named in its
/// phosphor-icons.json.
const PHOSPHOR: [char; 6] = ['\u{e26e}', '\u{e464}', '\u{e416}', '\u{e272}', '\u{e3da}', '\u{e3dc}'];

#[derive(Clone, Debug, PartialEq)]
enum Route {
    Home,
    Game(usize),
}

#[derive(Clone, Debug)]
enum Msg {
    Tab(usize),
    Back,
    Toast(&'static str),
    OpenDialog,
    CloseDialog,
    Confirmed,
    OpenKeyboard,
    Keyboard(KeyboardMsg),
    Wifi,
    Bluetooth,
    Airplane,
    Brightness(f32),
    Volume(f32),
    Language(usize),
    OpenLanguages,
    CloseLanguages,
    Options(usize),
    CloseOptions,
    Delete,
    Shelf(usize),
    Filter(usize),
    Layout(usize),
    Quality(usize),
    Star(usize),
    Open(usize),
    Dark,
    Comfortable,
    Accent(i8),
    Zoom(i8),
    Sounds,
    Downloading,
}

struct Gallery {
    nav: Nav<Route>,
    tab: usize,
    dark: bool,
    comfortable: bool,
    accent: usize,
    zoom: usize,
    sounds: bool,
    wifi: bool,
    bluetooth: bool,
    airplane: bool,
    brightness: f32,
    volume: f32,
    language: usize,
    quality: usize,
    starred: BTreeSet<usize>,
    name: String,
    keyboard: Option<Keyboard>,
    dialog: bool,
    toast: Option<(String, u32)>,
    toasts: u32,
    progress: f32,
    downloading: bool,
    /// The game whose menu is open.
    options: Option<usize>,
    languages_open: bool,
    shelf: usize,
    filter: BTreeSet<usize>,
    layout: usize,
}

impl Default for Gallery {
    fn default() -> Gallery {
        Gallery {
            nav: Nav::new(Route::Home),
            tab: 0,
            dark: true,
            comfortable: false,
            accent: 0,
            zoom: 0,
            sounds: true,
            wifi: true,
            bluetooth: false,
            airplane: false,
            brightness: 0.7,
            volume: 0.45,
            language: 0,
            quality: 1,
            starred: BTreeSet::from([0, 2]),
            name: String::new(),
            keyboard: None,
            dialog: false,
            toast: None,
            toasts: 0,
            progress: 0.35,
            downloading: false,
            options: None,
            languages_open: false,
            shelf: 0,
            filter: BTreeSet::from([0]),
            layout: 0,
        }
    }
}

fn percent(v: f32) -> String {
    format!("{}%", (v * 100.0).round() as i32)
}

impl Gallery {
    fn show(&mut self, text: impl Into<String>) {
        self.toasts += 1;
        self.toast = Some((text.into(), self.toasts));
    }

    fn components(&self) -> Element<Msg> {
        let wide = viewport().0 >= 1100.0;
        let card = |title: &str, body: Element<Msg>| {
            surface([column([text(title).style(Type::Title), body]).gap(18.0).fill_width().pad(24.0)])
                .elevation(1)
                .fill_width()
        };
        let buttons = grid(
            2,
            vec![
                button("Filled").on_press(Msg::Toast("Filled button")),
                button("Tonal").button_style(ButtonStyle::Tonal).on_press(Msg::Toast("Tonal button")),
                button("Outlined").button_style(ButtonStyle::Outlined).on_press(Msg::Toast("Outlined button")),
                button("With icon").icon(Icon::Star).on_press(Msg::Toast("Starred")),
                button("Text").button_style(ButtonStyle::Text).on_press(Msg::Toast("Text button")),
                button("Disabled").disabled(true).on_press(Msg::Toast("never")),
            ],
        )
        .gap(16.0)
        .fill_width();
        let controls = column([
            row([text("Wi-Fi").width(Size::Fill(1.0)), switch(self.wifi).on_press(Msg::Wifi)])
                .align(Align::Center)
                .fill_width(),
            row([text("Volume").width(Size::Fill(1.0)), text(percent(self.volume)).role(Role::OnSurfaceVariant)])
                .fill_width(),
            slider(self.volume).on_change(Msg::Volume, 0.05).fill_width(),
            row([spinner(), text("Working on it…").role(Role::OnSurfaceVariant)]).gap(14.0).align(Align::Center),
        ])
        .gap(12.0)
        .fill_width();
        let progress = column([
            row([
                text(if self.downloading { "Downloading update…" } else { "Update 0.2.0" }).width(Size::Fill(1.0)),
                text(percent(self.progress)).role(Role::OnSurfaceVariant),
            ])
            .fill_width(),
            progress(self.progress),
            button(if self.downloading { "Pause" } else { "Download" })
                .button_style(ButtonStyle::Tonal)
                .on_press(Msg::Downloading),
        ])
        .gap(16.0)
        .fill_width();
        let name = if self.name.is_empty() { "Tap to type a name".to_string() } else { self.name.clone() };
        let overlays = column([
            list_row("Name").detail(name).icon(Icon::Person).chevron().on_press_hint(Msg::OpenKeyboard, "Type"),
            list_row("Delete everything…").icon(Icon::Close).role(Role::Error).on_press(Msg::OpenDialog),
            list_row("Show a toast").icon(Icon::Check).on_press(Msg::Toast("Saved")),
        ])
        .fill_width();
        let chips = column([
            segmented(LAYOUTS.iter().map(|s| s.to_string()).collect(), self.layout, Msg::Layout),
            row(KINDS.iter().enumerate().map(|(i, k)| chip(*k, self.filter.contains(&i)).on_press(Msg::Filter(i))))
                .gap(10.0)
                .scroll()
                .fill_width(),
        ])
        .gap(18.0)
        .fill_width();
        let icon_buttons = column([
            row([
                icon_button(Icon::Gear).on_press_hint(Msg::Toast("Text icon button"), "Settings"),
                icon_button(Icon::Star).button_style(ButtonStyle::Tonal).on_press_hint(Msg::Toast("Starred"), "Star"),
                icon_button(Icon::Gamepad)
                    .button_style(ButtonStyle::Filled)
                    .on_press_hint(Msg::Toast("This is only a gallery"), "Play"),
                icon_button(Icon::Bag)
                    .button_style(ButtonStyle::Outlined)
                    .dot()
                    .on_press_hint(Msg::Toast("Nothing new in the store"), "Store"),
            ])
            .gap(14.0)
            .align(Align::Center),
            row([
                icon(Icon::Bag, 40.0).badge("3"),
                button("Updates").badge("2").button_style(ButtonStyle::Tonal).on_press(Msg::Toast("2 updates")),
            ])
            .gap(24.0)
            .align(Align::Center),
        ])
        .gap(18.0)
        .fill_width();
        let menus = column([
            list_row("Game options")
                .icon(Icon::Gamepad)
                .detail("A menu for Rocket Snail")
                .chevron()
                .on_press_hint(Msg::Options(1), "Open"),
            list_row("Language")
                .icon(Icon::Globe)
                .detail(LANGUAGES[self.language])
                .chevron()
                .on_press_hint(Msg::OpenLanguages, "Choose"),
        ])
        .fill_width();
        let picture = |src: ImageSource, fit: Fit, label: &'static str| {
            column([image(src).aspect(1.0).fit(fit), text(label).style(Type::Caption).role(Role::OnSurfaceVariant)])
                .gap(8.0)
                .fill_width()
                .focusable()
        };
        let images = grid(
            4,
            vec![
                picture(COVERS[1].clone(), Fit::Cover, "Cover"),
                picture(COVERS[1].clone(), Fit::Contain, "Contain"),
                picture(COVERS[1].clone(), Fit::Fill, "Fill"),
                picture("missing-cover.png".into(), Fit::Cover, "Missing"),
            ],
        )
        .gap(14.0)
        .fill_width();
        let cards = vec![
            card("Buttons", buttons),
            card("Controls", controls),
            card("Chips and segments", chips),
            card("Icon buttons and badges", icon_buttons),
            card("Progress", progress),
            card("Menus and pickers", menus),
            card("Keyboard, dialogs and toasts", overlays),
            card("Images", images),
        ];
        scrolling(grid(if wide { 2 } else { 1 }, cards).gap(24.0), 1180.0)
    }

    fn lists(&self) -> Element<Msg> {
        let mut rows = vec![
            section("Network"),
            list_row("Wi-Fi")
                .icon(Icon::Wifi)
                .detail(if self.wifi { "Home · 5 GHz" } else { "Off" })
                .with_switch(self.wifi)
                .on_press(Msg::Wifi),
            list_row("Bluetooth").icon(Icon::Network).with_switch(self.bluetooth).on_press(Msg::Bluetooth),
            list_row("Airplane mode").icon(Icon::Power).with_switch(self.airplane).on_press(Msg::Airplane),
            section("Display and sound"),
            list_row("Brightness")
                .icon(Icon::Sun)
                .with_slider(self.brightness, Some(percent(self.brightness)))
                .on_change(Msg::Brightness, 0.05),
            list_row("Volume")
                .icon(Icon::Speaker)
                .with_slider(self.volume, Some(percent(self.volume)))
                .on_change(Msg::Volume, 0.05),
            list_row("Language")
                .icon(Icon::Globe)
                .detail(LANGUAGES[self.language])
                .chevron()
                .on_press_hint(Msg::OpenLanguages, "Choose"),
            section("Performance"),
        ];
        for (i, q) in QUALITIES.iter().enumerate() {
            rows.push(list_row(*q).radio(self.quality == i).on_press(Msg::Quality(i)));
        }
        rows.extend([
            section("About"),
            list_row("Model").value("Gizlet R36S").focusable(),
            list_row("Storage").icon(Icon::Storage).value("12.4 GB free").focusable(),
            list_row("Checking for updates").busy().focusable(),
            list_row("Licenses").chevron().on_press(Msg::Toast("MIT, OFL and Apache 2.0")),
        ]);
        scrolling(column(rows), 860.0)
    }

    fn tiles(&self) -> Element<Msg> {
        let w = viewport().0.min(1180.0 + 140.0);
        let columns = ((w - 160.0) / 260.0).floor().clamp(2.0, 6.0) as usize;
        let tiles = (0..GAMES.len()).map(|i| self.game_tile(i)).collect();
        scrolling(grid(columns, tiles).gap(26.0), 1180.0)
    }

    /// A game's card, on the Tiles and Shelf tabs: A opens it, X opens its menu.
    fn game_tile(&self, i: usize) -> Element<Msg> {
        let (name, kind, color, icon) = GAMES[i];
        let mut t = tile(name, rgb(color))
            .detail(kind)
            .icon(icon)
            .on_press_hint(Msg::Open(i), "Open")
            .on_secondary(Msg::Options(i), "Options")
            .key(name);
        if let Some(cover) = COVERS.get(i) {
            t = t.image(cover.clone());
        }
        if self.starred.contains(&i) {
            t = t.badge("★");
        }
        t
    }

    fn shelf(&self) -> Element<Msg> {
        let cards = (0..GAMES.len()).map(|i| self.game_tile(i).fill()).collect();
        let (name, kind, ..) = GAMES[self.shelf];
        column([
            carousel(self.shelf, cards, Msg::Shelf),
            text(name).style(Type::Headline),
            text(kind).role(Role::OnSurfaceVariant),
        ])
        .gap(12.0)
        .center()
        .fill()
    }

    fn tokens(&self, theme: &Theme) -> Element<Msg> {
        let w = viewport().0.min(1100.0 + 140.0);
        let columns = ((w - 160.0) / 220.0).floor().clamp(2.0, 6.0) as usize;
        let c = theme.colors;
        let hexs = |col: rayui::ffi::Color| format!("#{:02X}{:02X}{:02X}", col.r, col.g, col.b);
        let colors = [
            ("Primary", c.primary),
            ("On primary", c.on_primary),
            ("Focus", c.focus),
            ("On focus", c.on_focus),
            ("Focus text", c.focus_text),
            ("Surface", c.surface),
            ("Surface variant", c.surface_variant),
            ("On surface", c.on_surface),
            ("On surface variant", c.on_surface_variant),
            ("Faint", c.faint),
            ("Outline", c.outline),
            ("Error", c.error),
            ("Success", c.success),
            ("Warning", c.warning),
            ("Background top", c.background_top),
            ("Background bottom", c.background_bottom),
        ];
        let swatches = colors.iter().map(|(n, col)| swatch(*col, *n, hexs(*col)).focusable()).collect();
        let mut type_rows: Vec<Element<Msg>> = Type::ALL
            .iter()
            .map(|t| {
                let s = theme.text(*t);
                row([
                    text(t.name()).style(*t).width(Size::Fill(1.0)),
                    text(format!("{} · {:?}", s.size, s.weight)).style(Type::Caption).role(Role::OnSurfaceVariant),
                ])
                .align(Align::Center)
                .fill_width()
                .focusable()
            })
            .collect();
        type_rows.push(text("你好，Gizlet！こんにちは").style(Type::Title));
        let shapes = [
            ("Small", theme.shape.small),
            ("Medium", theme.shape.medium),
            ("Large", theme.shape.large),
            ("Extra large", theme.shape.extra_large),
        ];
        let shape_cards = shapes
            .iter()
            .enumerate()
            .map(|(i, (n, r))| {
                let mut card = column([
                    text(*n).style(Type::BodyStrong),
                    text(format!("radius {r} · elevation {i}")).style(Type::Caption).role(Role::OnSurfaceVariant),
                ])
                .gap(6.0)
                .pad(20.0)
                .fill_width()
                .height(Size::Fixed(110.0));
                card = surface([card]).radius(*r).elevation(i as u8).fill_width().focusable();
                card
            })
            .collect();
        let icons = Icon::ALL
            .iter()
            .map(|i| column([icon(*i, 40.0)]).center().fill_width().height(Size::Fixed(64.0)))
            .collect();
        let d = theme.density;
        let content = column([
            section("Typography · 字体"),
            text("Gizlet 0123 · 简体中文").style(Type::Body),
            text("Gizlet 0123 · 简体中文").style(Type::BodyStrong),
            text("这段中文没有空格会在窄栏内自动换行，换到下一行也能读完整。Gizlet wraps Latin text too.")
                .wrap()
                .width(Size::Fixed(360.0)),
            button("Save · 保存").on_press(Msg::Toast("Saved · 已保存")),
            section("Color roles"),
            grid(columns, swatches).gap(20.0).fill_width(),
            section("Type scale"),
            column(type_rows).gap(10.0).fill_width(),
            section("Shape and elevation"),
            grid(columns.min(4), shape_cards).gap(24.0).fill_width(),
            section(format!("Density: {:?}", d.kind)),
            list_row("Row height").value(format!("{}", d.row_height)).focusable(),
            list_row("Control height").value(format!("{}", d.control_height)).focusable(),
            list_row("Smallest pointer target").value(format!("{}", d.min_target)).focusable(),
            list_row("Margin, gap, padding").value(format!("{} · {} · {}", d.margin, d.gap, d.padding)).focusable(),
            section("Motion"),
            list_row("Short, medium, long")
                .value(format!("{} s · {} s · {} s", theme.motion.short, theme.motion.medium, theme.motion.long))
                .focusable(),
            section("Icons"),
            grid(columns * 2, icons).gap(8.0).fill_width(),
            section("Phosphor icons in Gizlet Sans"),
            custom(|p, r, _| {
                let c = p.colors();
                if !p.fonts.has_phosphor() {
                    let note = "Run with GIZLET_FONT_DIR set to the Runtime's share/fonts";
                    p.text_mid(note, r.x, r.cy(), 20.0, Weight::Regular, c.on_surface_variant);
                    return;
                }
                let step = (r.w / PHOSPHOR.len() as f32).min(96.0);
                for (i, glyph) in PHOSPHOR.iter().enumerate() {
                    p.phosphor(*glyph, r.x + step * (i as f32 + 0.5), r.cy(), 46.0, Weight::Bold, c.on_surface);
                }
            })
            .fill_width()
            .height(Size::Fixed(64.0)),
        ])
        .gap(14.0);
        scrolling(content, 1100.0)
    }

    fn settings(&self) -> Element<Msg> {
        let content = column([
            section("Appearance"),
            list_row("Dark theme").icon(Icon::Moon).with_switch(self.dark).on_press(Msg::Dark),
            list_row("Touch density")
                .icon(Icon::Grid)
                .detail("Bigger rows and targets, for touch screens")
                .with_switch(self.comfortable)
                .on_press(Msg::Comfortable),
            list_row("Brand color").icon(Icon::Sun).choice(ACCENTS[self.accent].0).on_adjust(Msg::Accent),
            list_row("Zoom")
                .icon(Icon::Globe)
                .detail("Everything larger, so the screen holds less")
                .choice(ZOOMS[self.zoom].0)
                .on_adjust(Msg::Zoom),
            section("Sound"),
            list_row("Interface sounds").icon(Icon::Speaker).with_switch(self.sounds).on_press(Msg::Sounds),
            section("About"),
            list_row("rayui").value(format!("v{}", env!("CARGO_PKG_VERSION"))).focusable(),
            list_row("Source").value("github.com/gizlet/rayui").focusable(),
        ]);
        scrolling(content, 860.0)
    }

    fn game(&self, i: usize) -> Element<Msg> {
        let (name, kind, color, ic) = GAMES[i];
        let starred = self.starred.contains(&i);
        let art = column([icon(ic, 120.0).color(rgb(0xffffff))]).center().fill_width().height(Size::Fixed(240.0));
        let art = surface([art]).color(rgb(color)).radius(28.0).elevation(2).fill_width();
        let body = scrolling(
            column([
            art,
            row([
                column([text(name).style(Type::Headline), text(kind).role(Role::OnSurfaceVariant)]).gap(4.0).width(Size::Fill(1.0)),
                button(if starred { "Unstar" } else { "Star" })
                    .icon(Icon::Star)
                    .button_style(ButtonStyle::Tonal)
                    .on_press(Msg::Star(i)),
                button("Play").on_press(Msg::Toast("This is only a gallery")).autofocus(),
            ])
            .gap(16.0)
            .align(Align::Center)
            .fill_width(),
            text("A page pushed on the page stack. B or Escape goes back, and the focus returns to the tile that opened it.")
                .wrap()
                .role(Role::OnSurfaceVariant)
                .fill_width(),
        ])
        .gap(22.0),
            900.0,
        );
        page(name).key(("game", i)).body(body).on_back(Msg::Back).overlay(self.overlays()).into()
    }

    fn overlays(&self) -> Option<Element<Msg>> {
        if let Some(kb) = &self.keyboard {
            return Some(kb.view(Msg::Keyboard));
        }
        if self.dialog {
            return Some(
                dialog(
                    "Delete everything?",
                    "This is a gallery, so nothing is deleted. Dialogs keep the focus until they close.",
                )
                .action("Cancel", Msg::CloseDialog)
                .danger("Delete", Msg::Confirmed)
                .on_back(Msg::CloseDialog)
                .into(),
            );
        }
        if let Some(i) = self.options {
            let starred = self.starred.contains(&i);
            return Some(
                menu(GAMES[i].0)
                    .item(Icon::Gamepad, "Open", Msg::Open(i))
                    .item(Icon::Star, if starred { "Unstar" } else { "Star" }, Msg::Star(i))
                    .danger(Icon::Close, "Delete", Msg::Delete)
                    .on_back(Msg::CloseOptions)
                    .into(),
            );
        }
        if self.languages_open {
            return Some(
                picker("Language", LANGUAGES.iter().map(|s| s.to_string()).collect(), self.language, Msg::Language)
                    .on_back(Msg::CloseLanguages)
                    .into(),
            );
        }
        self.toast.as_ref().map(|(t, n)| toast(t.clone(), *n))
    }
}

impl App for Gallery {
    type Msg = Msg;

    fn title(&self) -> String {
        "rayui gallery".into()
    }

    fn zoom(&self) -> f32 {
        ZOOMS[self.zoom].1
    }

    fn theme(&self) -> Theme {
        let colors = if self.dark { ColorScheme::dark() } else { ColorScheme::light() };
        let colors = if self.accent == 0 { colors } else { colors.with_primary(rgb(ACCENTS[self.accent].1)) };
        let density = if self.comfortable { Density::comfortable() } else { Density::compact() };
        Theme::with_colors(colors).with_density(density)
    }

    fn sounds(&self) -> bool {
        self.sounds
    }

    fn seed_text(&self) -> Vec<String> {
        LANGUAGES
            .iter()
            .map(|s| s.to_string())
            .chain([
                "你好，Gizlet！こんにちは★".to_string(),
                "Typography · 字体 · 保存 · 已保存".to_string(),
                "这段中文没有空格会在窄栏内自动换行，换到下一行也能读完整。".to_string(),
                PHOSPHOR.iter().collect(),
            ])
            .collect()
    }

    fn tick(&mut self, cx: &mut Cx) -> bool {
        if !self.downloading {
            return false;
        }
        let _ = cx;
        self.progress = (self.progress + 0.004).min(1.0);
        if self.progress >= 1.0 {
            self.downloading = false;
            self.show("Download finished");
        }
        true
    }

    fn view(&self) -> Element<Msg> {
        if let Route::Game(i) = self.nav.top() {
            return self.game(*i);
        }
        let theme = self.theme();
        let body = match self.tab {
            0 => self.components(),
            1 => self.lists(),
            2 => self.tiles(),
            3 => self.shelf(),
            4 => self.tokens(&theme),
            _ => self.settings(),
        };
        page("rayui")
            .brand()
            .key(("tab", self.tab))
            .tabs(TABS.iter().map(|s| s.to_string()).collect(), self.tab, Msg::Tab)
            .body(body)
            .on_back_hint_if(!cfg!(target_os = "emscripten"), Msg::Back, "Quit")
            .overlay(self.overlays())
            .into()
    }

    fn update(&mut self, msg: Msg, cx: &mut Cx) {
        match msg {
            Msg::Tab(t) => self.tab = t,
            Msg::Back => {
                // In a browser the page stays open, so the first page does not quit.
                if !self.nav.pop() && !cfg!(target_os = "emscripten") {
                    cx.quit();
                }
            }
            Msg::Toast(t) => self.show(t),
            Msg::OpenDialog => self.dialog = true,
            Msg::CloseDialog => self.dialog = false,
            Msg::Confirmed => {
                self.dialog = false;
                self.show("Nothing was deleted");
            }
            Msg::OpenKeyboard => self.keyboard = Some(Keyboard::new("Your name", self.name.clone()).max_len(24)),
            Msg::Keyboard(m) => {
                if let Some(kb) = &mut self.keyboard {
                    match kb.update(m) {
                        Some(KeyboardEvent::Submit(t)) => {
                            self.name = t;
                            self.keyboard = None;
                            self.show("Name saved");
                        }
                        Some(KeyboardEvent::Cancel) => self.keyboard = None,
                        None => {}
                    }
                }
            }
            Msg::Wifi => self.wifi = !self.wifi,
            Msg::Bluetooth => self.bluetooth = !self.bluetooth,
            Msg::Airplane => self.airplane = !self.airplane,
            Msg::Brightness(v) => self.brightness = v,
            Msg::Volume(v) => self.volume = v,
            Msg::Language(i) => {
                self.language = i;
                self.languages_open = false;
            }
            Msg::OpenLanguages => self.languages_open = true,
            Msg::CloseLanguages => self.languages_open = false,
            Msg::Options(i) => self.options = Some(i),
            Msg::CloseOptions => self.options = None,
            Msg::Delete => {
                self.options = None;
                self.show("This is only a gallery");
            }
            Msg::Shelf(i) => self.shelf = i,
            Msg::Filter(i) => {
                if !self.filter.remove(&i) {
                    self.filter.insert(i);
                }
            }
            Msg::Layout(i) => self.layout = i,
            Msg::Quality(q) => self.quality = q,
            Msg::Star(i) => {
                self.options = None;
                if !self.starred.remove(&i) {
                    self.starred.insert(i);
                    self.show(format!("Starred {}", GAMES[i].0));
                }
            }
            Msg::Open(i) => {
                self.options = None;
                self.nav.push(Route::Game(i));
            }
            Msg::Dark => self.dark = !self.dark,
            Msg::Comfortable => self.comfortable = !self.comfortable,
            Msg::Accent(d) => self.accent = (self.accent as i8 + d).rem_euclid(ACCENTS.len() as i8) as usize,
            Msg::Zoom(d) => self.zoom = (self.zoom as i8 + d).rem_euclid(ZOOMS.len() as i8) as usize,
            Msg::Sounds => self.sounds = !self.sounds,
            Msg::Downloading => {
                if self.progress >= 1.0 {
                    self.progress = 0.0;
                }
                self.downloading = !self.downloading;
            }
        }
    }
}

fn main() {
    rayui::run(Gallery::default());
}

/// A page body that scrolls across the whole page but keeps its content at
/// most `max` wide, centered, so wide screens do not stretch it.
fn scrolling(content: Element<Msg>, max: f32) -> Element<Msg> {
    column([content.fill_width().max_width(max)])
        .align(Align::Center)
        .fill_width()
        .scroll()
        .fill()
        .padding(Insets::xy(14.0, 14.0))
}
