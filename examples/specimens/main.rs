//! One component, or one screen, per run, picked by `RENDER`, for the
//! pictures on rayui.gizlet.io. Components are drawn on the flat background
//! color so the picture can be trimmed. `specimens --list` prints each name
//! and whether it is a `part` or a whole `screen`; `scripts/specimens.sh`
//! renders them all into `web/components/`.

use rayui::prelude::*;

#[derive(Clone, Debug)]
enum Msg {
    Nothing,
}

/// Every specimen, and whether it is a part of a screen or a whole one.
const SPECIMENS: [(&str, &str); 22] = [
    ("buttons", "part"),
    ("icon-buttons", "part"),
    ("segmented", "part"),
    ("badges", "part"),
    ("progress", "part"),
    ("toast", "screen"),
    ("tiles", "part"),
    ("carousel", "screen"),
    ("dialog", "screen"),
    ("menu", "screen"),
    ("lists", "part"),
    ("divider", "part"),
    ("images", "part"),
    ("page", "screen"),
    ("checkboxes", "part"),
    ("picker", "screen"),
    ("chips", "part"),
    ("switches", "part"),
    ("sliders", "part"),
    ("fields", "part"),
    ("keyboard", "screen"),
    ("swatches", "part"),
];

const COVERS: [ImageSource; 4] = [
    ImageSource::bytes("overeaten", include_bytes!("../gallery/art/overeaten.png")),
    ImageSource::bytes("rocket-snail", include_bytes!("../gallery/art/rocket-snail.png")),
    ImageSource::bytes("tile-garden", include_bytes!("../gallery/art/tile-garden.png")),
    ImageSource::bytes("night-shift", include_bytes!("../gallery/art/night-shift.png")),
];

const GAMES: [(&str, &str, u32, Icon); 6] = [
    ("Overeaten", "Arcade", 0xb04b43, Icon::Star),
    ("Rocket Snail", "Racing", 0x7b4dff, Icon::Bolt),
    ("Tile Garden", "Puzzle", 0x2f9e6e, Icon::Grid),
    ("Night Shift", "Adventure", 0x2c3e73, Icon::Moon),
    ("Sun Chaser", "Platformer", 0xe08a1e, Icon::Sun),
    ("Echo Radio", "Media", 0x1c8fb5, Icon::Speaker),
];

const TABS: [&str; 6] = ["Components", "Lists", "Tiles", "Shelf", "Tokens", "Settings"];

fn tabs() -> Vec<String> {
    TABS.iter().map(|s| s.to_string()).collect()
}

fn fixed(el: Element<Msg>, w: f32) -> Element<Msg> {
    el.width(Size::Fixed(w))
}

fn game(i: usize) -> Element<Msg> {
    let (name, kind, color, icon) = GAMES[i];
    let mut t = tile(name, rgb(color)).detail(kind).icon(icon);
    if let Some(cover) = COVERS.get(i) {
        t = t.image(cover.clone());
    }
    t
}

fn settings() -> Element<Msg> {
    column([
        section("Network"),
        list_row("Wi-Fi").icon(Icon::Wifi).detail("Home · 5 GHz").with_switch(true),
        list_row("Bluetooth").icon(Icon::Network).with_switch(false),
        section("Display and sound"),
        list_row("Brightness").icon(Icon::Sun).with_slider(0.7, Some("70%".into())),
        list_row("Language").icon(Icon::Globe).detail("English").chevron(),
    ])
    .fill_width()
    .scroll()
    .fill()
}

fn games_page(title: &str, tab: usize, overlay: Option<Element<Msg>>) -> Element<Msg> {
    let tiles = (0..6).map(game).collect();
    page(title).brand().tabs(tabs(), tab, |_| Msg::Nothing).body(grid(3, tiles).gap(26.0)).overlay(overlay).into()
}

struct Specimen {
    name: String,
}

impl Specimen {
    /// A part of a screen, centered on the flat background.
    fn part(&self) -> Element<Msg> {
        match self.name.as_str() {
            "buttons" => row([
                button("Filled"),
                button("Tonal").button_style(ButtonStyle::Tonal),
                button("Outlined").button_style(ButtonStyle::Outlined),
                button("Text").button_style(ButtonStyle::Text),
                button("Delete").button_style(ButtonStyle::Danger),
            ])
            .gap(16.0),
            "icon-buttons" => row([
                icon_button(Icon::Gear),
                icon_button(Icon::Star).button_style(ButtonStyle::Tonal),
                icon_button(Icon::Gamepad).button_style(ButtonStyle::Filled),
                icon_button(Icon::Bag).button_style(ButtonStyle::Outlined),
            ])
            .gap(16.0),
            "segmented" => {
                segmented(["Grid", "List", "Compact"].iter().map(|s| s.to_string()).collect(), 0, |_| Msg::Nothing)
            }
            "badges" => column([
                row([
                    icon(Icon::Bag, 40.0).badge("3"),
                    icon_button(Icon::Gear).dot(),
                    button("Updates").badge("2"),
                    button("Downloads").badge("99+").button_style(ButtonStyle::Tonal),
                ])
                .gap(24.0)
                .align(Align::Center),
                fixed(list_row("Downloads").icon(Icon::Storage).badge("NEW").chevron(), 560.0),
            ])
            .gap(18.0)
            .align(Align::Center),
            "progress" => fixed(
                column([
                    progress(0.35),
                    row([spinner(), text("Working on it…").role(Role::OnSurfaceVariant)])
                        .gap(14.0)
                        .align(Align::Center),
                ])
                .gap(22.0),
                420.0,
            ),
            "tiles" => row([fixed(game(0).badge("★"), 230.0), fixed(game(1), 230.0), fixed(game(4), 230.0)]).gap(26.0),
            "lists" => fixed(
                column([
                    list_row("Wi-Fi").icon(Icon::Wifi).detail("Home · 5 GHz").with_switch(true),
                    list_row("Brightness").icon(Icon::Sun).with_slider(0.7, Some("70%".into())),
                    list_row("Storage").icon(Icon::Storage).value("12.4 GB free"),
                    list_row("Licenses").chevron(),
                    list_row("Checking for updates").busy(),
                ]),
                620.0,
            ),
            "divider" => {
                fixed(column([text("Above"), divider(), text("Below").role(Role::OnSurfaceVariant)]).gap(12.0), 360.0)
            }
            "images" => row([
                fixed(image(COVERS[1].clone()).aspect(1.0), 180.0),
                fixed(image(COVERS[1].clone()).aspect(1.0).fit(Fit::Contain), 180.0),
                fixed(image(COVERS[1].clone()).aspect(1.0).fit(Fit::Fill), 180.0),
            ])
            .gap(16.0),
            "checkboxes" => fixed(
                column([
                    section("Downloads"),
                    list_row("Covers").checked(true),
                    list_row("Screenshots").checked(true),
                    list_row("Manuals").checked(false),
                ]),
                560.0,
            ),
            "chips" => row([
                chip("All", true),
                chip("Starred", false).icon(Icon::Star),
                chip("Arcade", false),
                chip("Puzzle", false),
                chip("Racing", false),
            ])
            .gap(10.0),
            "switches" => {
                row([switch(true), switch(false), switch(true).disabled(true)]).gap(24.0).align(Align::Center)
            }
            "sliders" => fixed(column([slider(0.45).fill_width()]), 380.0),
            "fields" => fixed(
                column([field("", "Your name"), field("Gizlet", ""), field("secret", "").masked(true)]).gap(14.0),
                460.0,
            ),
            "swatches" => row([
                fixed(swatch(rgb(0x34b6ff), "Primary", "#34B6FF"), 200.0),
                fixed(swatch(rgb(0x262a32), "Surface", "#262A32"), 200.0),
                fixed(swatch(rgb(0xff5d63), "Error", "#FF5D63"), 200.0),
            ])
            .gap(20.0),
            _ => text(format!("No specimen called {}", self.name)),
        }
    }
}

impl App for Specimen {
    type Msg = Msg;

    fn title(&self) -> String {
        format!("rayui specimen: {}", self.name)
    }

    fn sounds(&self) -> bool {
        false
    }

    fn view(&self) -> Element<Msg> {
        match self.name.as_str() {
            "page" => page("rayui").brand().tabs(tabs(), 1, |_| Msg::Nothing).body(settings()).into(),
            "toast" => page("Settings").body(settings()).overlay(Some(toast("Name saved", 1))).into(),
            "dialog" => page("Settings")
                .body(settings())
                .overlay(Some(
                    dialog("Delete everything?", "Nothing is kept: games, saves and settings go.")
                        .action("Cancel", Msg::Nothing)
                        .danger("Delete", Msg::Nothing)
                        .on_back(Msg::Nothing)
                        .into(),
                ))
                .into(),
            "keyboard" => page("Settings")
                .body(settings())
                .overlay(Some(Keyboard::new("Your name", "Gizlet").view(|_| Msg::Nothing)))
                .into(),
            "menu" => games_page(
                "rayui",
                2,
                Some(
                    menu("Rocket Snail")
                        .item(Icon::Gamepad, "Open", Msg::Nothing)
                        .item(Icon::Star, "Star", Msg::Nothing)
                        .danger(Icon::Close, "Delete", Msg::Nothing)
                        .on_back(Msg::Nothing)
                        .into(),
                ),
            ),
            "picker" => page("Settings")
                .body(settings())
                .overlay(Some(
                    picker(
                        "Language",
                        ["English", "简体中文", "繁體中文", "日本語", "Deutsch", "Français"]
                            .iter()
                            .map(|s| s.to_string())
                            .collect(),
                        1,
                        |_| Msg::Nothing,
                    )
                    .on_back(Msg::Nothing)
                    .into(),
                ))
                .into(),
            "carousel" => {
                let cards = (0..6).map(|i| game(i).on_press(Msg::Nothing).fill()).collect();
                let body = column([
                    carousel(1, cards, |_| Msg::Nothing),
                    text("Rocket Snail").style(Type::Headline),
                    text("Racing").role(Role::OnSurfaceVariant),
                ])
                .gap(12.0)
                .center()
                .fill();
                page("rayui").brand().tabs(tabs(), 3, |_| Msg::Nothing).body(body).into()
            }
            _ => column([self.part()]).center().fill(),
        }
    }

    fn update(&mut self, _msg: Msg, _cx: &mut Cx) {}

    fn seed_text(&self) -> Vec<String> {
        vec!["简体中文繁體中文日本語…·★".into()]
    }
}

fn main() {
    if std::env::args().nth(1).as_deref() == Some("--list") {
        for (name, kind) in SPECIMENS {
            println!("{name} {kind}");
        }
        return;
    }
    let name = std::env::var("RENDER").unwrap_or_else(|_| "buttons".into());
    rayui::run(Specimen { name });
}
