//! glass-shell: a phone shell for Hyprland in a translucent "glass" style.
//!
//! Every piece is a layer-shell surface: wallpaper (background), home screen
//! (bottom), status bar and home bar (top/overlay), and three sheets that
//! slide in on the overlay layer: cover screen, control center, app switcher,
//! power menu.
//! The blur behind the glass comes from Hyprland layer rules (see hyprland.conf).
//!
//! `glass-shell [cover|home|control|switcher|power]` talks to the running instance.

use gtk::{gio, glib, pango, prelude::*};
use gtk4 as gtk;
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use std::{
    cell::{Cell, OnceCell},
    fs,
    path::{Path, PathBuf},
    process::Command,
    rc::Rc,
};

const CSS: &str = include_str!("../style.css");
const FULL: [Edge; 4] = [Edge::Left, Edge::Right, Edge::Top, Edge::Bottom];
const PER_PAGE: usize = 24;
const DOCK: [&str; 4] = [
    "foot.desktop",
    "firefox.desktop",
    "org.gnome.Nautilus.desktop",
    "org.gnome.Settings.desktop",
];
/// workspace that is kept empty so the home screen shows through
const HOME_WS: u32 = 1;
const MONITOR: &str = "DSI-1";

struct Ui {
    cover: Sheet,
    control: Sheet,
    switcher: Sheet,
    power: Sheet,
    cards: gtk::Box,
    refresh_control: Box<dyn Fn()>,
}

thread_local! {
    static UI: OnceCell<Ui> = const { OnceCell::new() };
}

fn with_ui(f: impl FnOnce(&Ui)) {
    UI.with(|c| c.get().map(f));
}

fn main() -> glib::ExitCode {
    let app = gtk::Application::builder()
        .application_id("org.waffle.GlassShell")
        .flags(gio::ApplicationFlags::HANDLES_COMMAND_LINE)
        .build();
    app.connect_startup(|app| {
        let css = gtk::CssProvider::new();
        css.load_from_string(CSS);
        gtk::style_context_add_provider_for_display(
            &gtk::gdk::Display::default().expect("no display"),
            &css,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
        std::mem::forget(app.hold());
    });
    app.connect_command_line(|app, cl| {
        if UI.with(|c| c.get().is_none()) {
            build(app);
        }
        match cl.arguments().get(1).and_then(|a| a.to_str()) {
            // the power key sends "cover" on release, also after a long press opened the menu
            Some("cover") => with_ui(|u| {
                if !u.power.win.is_visible() {
                    u.cover.show()
                }
            }),
            Some("home") => go_home(),
            Some("control") => open_control(),
            Some("switcher") => open_switcher(),
            Some("power") => with_ui(|u| u.power.show()),
            _ => {}
        }
        glib::ExitCode::SUCCESS
    });
    app.run()
}

fn build(app: &gtk::Application) {
    let glass = gtk::CssProvider::new();
    let t = read(glass_path()).parse::<f64>().unwrap_or(0.35);
    apply_glass(&glass, t);
    gtk::style_context_add_provider_for_display(
        &gtk::gdk::Display::default().unwrap(),
        &glass,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 1,
    );

    let wall = surface(app, "glass-wallpaper", Layer::Background, &FULL);
    wall.set_exclusive_zone(-1);
    wall.set_child(Some(&boxed(gtk::Orientation::Vertical, 0, &["wallpaper"])));
    wall.present();

    homebar(app).present();
    let (bar, bar_tick) = status_bar(app);
    bar.present();
    home(app, &apps()).present();

    let (cover_view, cover_tick) = cover();
    let cover = Sheet::new(app, "glass-cover", gtk::RevealerTransitionType::SlideDown, &cover_view, false, true);
    let (panel, refresh_control) = control_panel(&glass, t);
    let control = Sheet::new(app, "glass-control", gtk::RevealerTransitionType::SlideDown, &panel, true, true);
    let cards = boxed(gtk::Orientation::Horizontal, 18, &["cards"]);
    cards.set_halign(gtk::Align::Center);
    let scroll = gtk::ScrolledWindow::builder()
        .child(&cards)
        .vscrollbar_policy(gtk::PolicyType::Never)
        .valign(gtk::Align::Center)
        .build();
    let switcher = Sheet::new(app, "glass-switcher", gtk::RevealerTransitionType::Crossfade, &scroll, true, false);
    let power = Sheet::new(app, "glass-power", gtk::RevealerTransitionType::Crossfade, &power_menu(), true, false);

    UI.with(|c| {
        let _ = c.set(Ui { cover, control, switcher, power, cards, refresh_control });
    });

    let tick = move || {
        bar_tick();
        cover_tick();
    };
    tick();
    glib::timeout_add_seconds_local(1, move || {
        tick();
        glib::ControlFlow::Continue
    });
    with_ui(|u| u.cover.show());
}

// ---------------------------------------------------------------- plumbing

fn surface(app: &gtk::Application, ns: &str, layer: Layer, edges: &[Edge]) -> gtk::ApplicationWindow {
    let w = gtk::ApplicationWindow::new(app);
    w.init_layer_shell();
    w.set_layer(layer);
    w.set_namespace(Some(ns));
    w.set_keyboard_mode(KeyboardMode::None);
    for e in edges {
        w.set_anchor(*e, true);
    }
    w
}

fn boxed(o: gtk::Orientation, spacing: i32, css: &[&str]) -> gtk::Box {
    let b = gtk::Box::new(o, spacing);
    for c in css {
        b.add_css_class(c);
    }
    b
}

fn label(text: &str, css: &str) -> gtk::Label {
    gtk::Label::builder().label(text).css_classes([css]).build()
}

/// An overlay surface whose content slides in and out.
#[derive(Clone)]
struct Sheet {
    win: gtk::ApplicationWindow,
    rev: gtk::Revealer,
}

impl Sheet {
    fn new(
        app: &gtk::Application,
        ns: &str,
        transition: gtk::RevealerTransitionType,
        content: &impl IsA<gtk::Widget>,
        dim: bool,
        swipe_up_closes: bool,
    ) -> Self {
        let win = surface(app, ns, Layer::Overlay, &FULL);
        win.set_exclusive_zone(-1);
        let rev = gtk::Revealer::builder()
            .transition_type(transition)
            .transition_duration(300)
            .child(content)
            .build();
        let root = gtk::Overlay::new();
        let back = gtk::Box::new(gtk::Orientation::Vertical, 0);
        if dim {
            back.add_css_class("dim");
        }
        root.set_child(Some(&back));
        root.add_overlay(&rev);
        win.set_child(Some(&root));
        let sheet = Sheet { win, rev };

        let w = sheet.win.clone();
        sheet.rev.connect_child_revealed_notify(move |r| {
            if !r.is_child_revealed() {
                w.set_visible(false);
            }
        });
        if dim {
            // a tap outside the content closes the sheet
            let click = gtk::GestureClick::new();
            let (s, content) = (sheet.clone(), content.clone().upcast::<gtk::Widget>());
            click.connect_released(move |g, _, x, y| {
                let hit = g.widget().and_then(|r| r.pick(x, y, gtk::PickFlags::DEFAULT));
                if !hit.is_some_and(|w| w == content || w.is_ancestor(&content)) {
                    s.hide();
                }
            });
            root.add_controller(click);
        }
        if swipe_up_closes {
            let drag = gtk::GestureDrag::new();
            let s = sheet.clone();
            drag.connect_drag_end(move |_, dx, dy| {
                if dy < -60.0 && dy.abs() > dx.abs() {
                    s.hide();
                }
            });
            root.add_controller(drag);
        }
        sheet
    }
    fn show(&self) {
        self.win.set_visible(true);
        self.rev.set_reveal_child(true);
    }
    fn hide(&self) {
        self.rev.set_reveal_child(false);
    }
}

fn hypr(args: &[&str]) -> Option<String> {
    let out = Command::new("hyprctl").args(args).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Hyprland 0.57+ dispatchers are Lua expressions
fn dsp(lua: &str) {
    hypr(&["dispatch", lua]);
}

fn run(cmd: &str, args: &[&str]) {
    if let Err(e) = Command::new(cmd).args(args).status() {
        eprintln!("{cmd}: {e}");
    }
}

fn read(p: impl AsRef<Path>) -> String {
    fs::read_to_string(p).unwrap_or_default().trim().to_string()
}

fn battery() -> Option<(u32, bool)> {
    fs::read_dir("/sys/class/power_supply").ok()?.flatten().find_map(|e| {
        let p = e.path();
        (read(p.join("type")) == "Battery").then(|| {
            let cap = read(p.join("capacity")).parse().ok()?;
            Some((cap, read(p.join("status")) == "Charging"))
        })?
    })
}

fn wifi_up() -> bool {
    read("/sys/class/net/wlan0/operstate") == "up"
}

/// soft-blocked state of every rfkill switch of this type ("all" = any type)
fn rfkill_blocked(kind: &str) -> bool {
    let Ok(dir) = fs::read_dir("/sys/class/rfkill") else { return false };
    let states: Vec<bool> = dir
        .flatten()
        .filter(|e| kind == "all" || read(e.path().join("type")) == kind)
        .map(|e| read(e.path().join("soft")) == "1")
        .collect();
    !states.is_empty() && states.iter().all(|b| *b)
}

fn backlight_percent() -> Option<f64> {
    let p = fs::read_dir("/sys/class/backlight").ok()?.flatten().next()?.path();
    let cur: f64 = read(p.join("brightness")).parse().ok()?;
    let max: f64 = read(p.join("max_brightness")).parse().ok()?;
    Some(cur * 100.0 / max)
}

fn glass_path() -> PathBuf {
    glib::user_config_dir().join("glass-shell/glass")
}

/// t = 0: clear glass, t = 1: frosted, nearly opaque (the iOS 27 style slider)
fn apply_glass(p: &gtk::CssProvider, t: f64) {
    let lerp = |a: f64, b: f64| a + (b - a) * t;
    let c = lerp(255.0, 34.0) as u8;
    p.load_from_string(&format!(
        "@define-color glass rgba({c},{c},{},{:.2});\n@define-color glassedge rgba(255,255,255,{:.2});",
        lerp(255.0, 44.0) as u8,
        lerp(0.10, 0.86),
        lerp(0.45, 0.14),
    ));
}

// ---------------------------------------------------------------- apps

fn apps() -> Vec<gio::AppInfo> {
    let mut v: Vec<_> = gio::AppInfo::all().into_iter().filter(|a| a.should_show()).collect();
    v.sort_by_key(|a| a.display_name().to_lowercase());
    v
}

fn launch(a: &gio::AppInfo) {
    // every app gets its own workspace; HOME_WS stays empty for the home screen
    dsp(r#"hl.dsp.focus({ workspace = "emptyn" })"#);
    if let Err(e) = a.launch(&[], None::<&gio::AppLaunchContext>) {
        eprintln!("launch {}: {e}", a.display_name());
    }
}

fn app_icon(gicon: Option<gio::Icon>, size: i32) -> gtk::Image {
    let img = gtk::Image::builder().pixel_size(size).build();
    match gicon {
        Some(i) => img.set_from_gicon(&i),
        None => img.set_icon_name(Some("application-x-executable")),
    }
    img
}

fn tile(app: &gio::AppInfo, with_label: bool) -> gtk::Button {
    let img = app_icon(app.icon(), 50);
    img.set_hexpand(true);
    img.set_vexpand(true);
    img.set_halign(gtk::Align::Center);
    img.set_valign(gtk::Align::Center);
    let frame = boxed(gtk::Orientation::Vertical, 0, &["icon"]);
    frame.set_halign(gtk::Align::Center);
    frame.set_valign(gtk::Align::Center);
    // set explicitly so the image's expand flags do not propagate up and stretch the dock
    frame.set_hexpand(false);
    frame.set_vexpand(false);
    frame.append(&img);
    let b = boxed(gtk::Orientation::Vertical, 6, &[]);
    b.append(&frame);
    if with_label {
        let l = label(&app.display_name(), "app-label");
        l.set_max_width_chars(9);
        l.set_ellipsize(pango::EllipsizeMode::End);
        b.append(&l);
    }
    let btn = gtk::Button::builder().child(&b).css_classes(["app"]).build();
    let a = app.clone();
    btn.connect_clicked(move |_| launch(&a));
    btn
}

// ---------------------------------------------------------------- home

fn home(app: &gtk::Application, apps: &[gio::AppInfo]) -> gtk::ApplicationWindow {
    let w = surface(app, "glass-home", Layer::Bottom, &FULL);
    let mut dock: Vec<_> = DOCK
        .iter()
        .filter_map(|id| apps.iter().find(|a| a.id().as_deref() == Some(*id)))
        .cloned()
        .collect();
    if dock.is_empty() {
        dock = apps.iter().take(4).cloned().collect();
    }
    let rest: Vec<_> = apps.iter().filter(|a| !dock.contains(a)).cloned().collect();

    let stack = gtk::Stack::builder()
        .transition_type(gtk::StackTransitionType::SlideLeftRight)
        .transition_duration(260)
        .vexpand(true)
        .build();
    let dots = boxed(gtk::Orientation::Horizontal, 8, &["dots"]);
    dots.set_halign(gtk::Align::Center);
    let pages = rest.chunks(PER_PAGE).count().max(1);
    for i in 0..pages {
        let g = gtk::Grid::builder()
            .column_homogeneous(true)
            .row_spacing(22)
            .valign(gtk::Align::Start)
            .css_classes(["page"])
            .build();
        for (j, a) in rest.iter().skip(i * PER_PAGE).take(PER_PAGE).enumerate() {
            g.attach(&tile(a, true), (j % 4) as i32, (j / 4) as i32, 1, 1);
        }
        stack.add_named(&g, Some(&i.to_string()));
        dots.append(&boxed(gtk::Orientation::Horizontal, 0, &["dot"]));
    }
    let set_dot = {
        let dots = dots.clone();
        move |page: usize| {
            let mut c = dots.first_child();
            let mut i = 0;
            while let Some(d) = c {
                if i == page {
                    d.add_css_class("active");
                } else {
                    d.remove_css_class("active");
                }
                c = d.next_sibling();
                i += 1;
            }
        }
    };
    set_dot(0);
    dots.set_visible(pages > 1);

    let swipe = gtk::GestureDrag::new();
    let s = stack.clone();
    swipe.connect_drag_end(move |_, dx, dy| {
        if dx.abs() < 60.0 || dx.abs() < dy.abs() {
            return;
        }
        let cur: i64 = s.visible_child_name().and_then(|n| n.parse().ok()).unwrap_or(0);
        let next = (cur + if dx < 0.0 { 1 } else { -1 }).clamp(0, pages as i64 - 1);
        s.set_visible_child_name(&next.to_string());
        set_dot(next as usize);
    });
    stack.add_controller(swipe);

    let dock_box = boxed(gtk::Orientation::Horizontal, 0, &["dock", "glass"]);
    dock_box.set_homogeneous(true);
    for a in &dock {
        dock_box.append(&tile(a, false));
    }

    let v = boxed(gtk::Orientation::Vertical, 14, &["home"]);
    v.append(&stack);
    v.append(&dots);
    v.append(&dock_box);
    w.set_child(Some(&v));
    w
}

// ---------------------------------------------------------------- bars

fn status_bar(app: &gtk::Application) -> (gtk::ApplicationWindow, impl Fn()) {
    let w = surface(app, "glass-bar", Layer::Top, &[Edge::Top, Edge::Left, Edge::Right]);
    w.auto_exclusive_zone_enable();
    let time = label("", "bar-time");
    let wifi = gtk::Image::builder().pixel_size(16).build();
    let pct = label("", "bar-pct");
    let batt = gtk::LevelBar::builder()
        .min_value(0.0)
        .max_value(100.0)
        .valign(gtk::Align::Center)
        .css_classes(["batt"])
        .build();
    batt.remove_offset_value(Some(gtk::LEVEL_BAR_OFFSET_LOW));
    batt.remove_offset_value(Some(gtk::LEVEL_BAR_OFFSET_HIGH));
    batt.remove_offset_value(Some(gtk::LEVEL_BAR_OFFSET_FULL));
    let end = boxed(gtk::Orientation::Horizontal, 7, &[]);
    end.append(&wifi);
    end.append(&pct);
    end.append(&batt);
    let cb = gtk::CenterBox::builder().start_widget(&time).end_widget(&end).css_classes(["bar"]).build();
    w.set_child(Some(&cb));

    // pull down (or tap) the bar for the control center
    let drag = gtk::GestureDrag::new();
    drag.connect_drag_end(|_, _, dy| {
        if dy > 20.0 {
            open_control();
        }
    });
    cb.add_controller(drag);
    let click = gtk::GestureClick::new();
    click.connect_released(|_, _, _, _| open_control());
    cb.add_controller(click);

    let tick = move || {
        if let Ok(now) = glib::DateTime::now_local() {
            time.set_label(&now.format("%H:%M").unwrap_or_default());
        }
        wifi.set_icon_name(Some(if wifi_up() {
            "network-wireless-signal-excellent-symbolic"
        } else {
            "network-wireless-offline-symbolic"
        }));
        match battery() {
            Some((cap, charging)) => {
                pct.set_label(&format!("{cap}"));
                batt.set_value(cap as f64);
                if charging {
                    batt.add_css_class("charging");
                } else {
                    batt.remove_css_class("charging");
                }
                if cap <= 20 && !charging {
                    batt.add_css_class("low");
                } else {
                    batt.remove_css_class("low");
                }
            }
            None => {
                pct.set_label("");
                batt.set_visible(false);
            }
        }
    };
    (w, tick)
}

fn homebar(app: &gtk::Application) -> gtk::ApplicationWindow {
    let w = surface(app, "glass-homebar", Layer::Overlay, &[Edge::Bottom, Edge::Left, Edge::Right]);
    w.auto_exclusive_zone_enable();
    let pill = boxed(gtk::Orientation::Horizontal, 0, &["homebar-pill"]);
    pill.set_halign(gtk::Align::Center);
    pill.set_valign(gtk::Align::Center);
    let b = boxed(gtk::Orientation::Horizontal, 0, &["homebar"]);
    pill.set_hexpand(true);
    b.append(&pill);
    w.set_child(Some(&b));

    // short swipe up: home; long swipe up: app switcher
    let drag = gtk::GestureDrag::new();
    drag.connect_drag_end(|_, _, dy| {
        if dy < -140.0 {
            open_switcher();
        } else if dy < -15.0 {
            go_home();
        }
    });
    b.add_controller(drag);
    let click = gtk::GestureClick::new();
    click.connect_released(|_, _, _, _| go_home());
    b.add_controller(click);
    w
}

fn go_home() {
    with_ui(|u| {
        u.cover.hide();
        u.control.hide();
        u.switcher.hide();
        u.power.hide();
    });
    dsp(&format!("hl.dsp.focus({{ workspace = {HOME_WS} }})"));
}

// ---------------------------------------------------------------- cover

fn cover() -> (gtk::Box, impl Fn()) {
    let date = label("", "cover-date");
    let time = label("", "cover-time");
    let hint = label("Смахните вверх, чтобы открыть", "cover-hint");
    hint.set_vexpand(true);
    hint.set_valign(gtk::Align::End);
    let v = boxed(gtk::Orientation::Vertical, 0, &["wallpaper", "cover"]);
    v.set_vexpand(true);
    v.append(&date);
    v.append(&time);
    v.append(&hint);
    let tick = move || {
        if let Ok(now) = glib::DateTime::now_local() {
            time.set_label(&now.format("%H:%M").unwrap_or_default());
            let (d, m) = (now.day_of_month(), now.month() as usize);
            const MONTHS: [&str; 12] = [
                "января", "февраля", "марта", "апреля", "мая", "июня",
                "июля", "августа", "сентября", "октября", "ноября", "декабря",
            ];
            const DAYS: [&str; 7] =
                ["понедельник", "вторник", "среда", "четверг", "пятница", "суббота", "воскресенье"];
            let wd = DAYS[(now.day_of_week() as usize).clamp(1, 7) - 1];
            date.set_label(&format!("{wd}, {d} {}", MONTHS[m.clamp(1, 12) - 1]));
        }
    };
    (v, tick)
}

// ---------------------------------------------------------------- power menu

/// Android-style menu on a long press of the power key.
fn power_menu() -> gtk::Box {
    let v = boxed(gtk::Orientation::Vertical, 14, &["power"]);
    v.set_halign(gtk::Align::Center);
    v.set_valign(gtk::Align::Center);
    for (icon, text, action) in [
        ("system-shutdown-symbolic", "Выключить", "poweroff"),
        ("system-reboot-symbolic", "Перезагрузить", "reboot"),
    ] {
        let row = boxed(gtk::Orientation::Horizontal, 16, &[]);
        let badge = boxed(gtk::Orientation::Vertical, 0, &["power-icon"]);
        let img = gtk::Image::builder().icon_name(icon).pixel_size(26).vexpand(true).build();
        badge.append(&img);
        badge.set_hexpand(false);
        badge.set_vexpand(false);
        row.append(&badge);
        row.append(&label(text, "power-label"));
        let b = gtk::Button::builder().child(&row).css_classes(["glass", "power-item"]).build();
        b.connect_clicked(move |_| {
            with_ui(|u| u.power.hide());
            // logind does the work; polkit allows it for wheel (see install.sh)
            if let Err(e) = Command::new("systemctl").arg(action).spawn() {
                eprintln!("systemctl {action}: {e}");
            }
        });
        v.append(&b);
    }
    v
}

// ---------------------------------------------------------------- control center

fn open_control() {
    with_ui(|u| {
        (u.refresh_control)();
        u.control.show();
    });
}

fn round_toggle(icon: &str, on_change: impl Fn(bool) + 'static, quiet: Rc<Cell<bool>>) -> gtk::ToggleButton {
    let t = gtk::ToggleButton::builder()
        .child(&gtk::Image::builder().icon_name(icon).pixel_size(24).build())
        .css_classes(["round"])
        .halign(gtk::Align::Center)
        .valign(gtk::Align::Center)
        .build();
    t.connect_toggled(move |t| {
        if !quiet.get() {
            on_change(t.is_active());
        }
    });
    t
}

fn pill_slider(icon: &str) -> (gtk::Overlay, gtk::Scale) {
    let s = gtk::Scale::with_range(gtk::Orientation::Vertical, 0.0, 100.0, 1.0);
    s.set_inverted(true);
    s.set_vexpand(true);
    s.add_css_class("pill");
    let o = gtk::Overlay::new();
    o.set_child(Some(&s));
    let img = gtk::Image::builder()
        .icon_name(icon)
        .pixel_size(22)
        .valign(gtk::Align::End)
        .halign(gtk::Align::Center)
        .css_classes(["pill-icon"])
        .can_target(false)
        .build();
    o.add_overlay(&img);
    (o, s)
}

fn control_panel(glass: &gtk::CssProvider, glass_t: f64) -> (gtk::Grid, Box<dyn Fn()>) {
    let quiet = Rc::new(Cell::new(false));
    let grid = gtk::Grid::builder()
        .row_spacing(14)
        .column_spacing(14)
        .column_homogeneous(true)
        .row_homogeneous(true)
        .halign(gtk::Align::Center)
        .valign(gtk::Align::Start)
        .css_classes(["panel"])
        .build();

    let wifi = round_toggle(
        "network-wireless-symbolic",
        |on| run("rfkill", &[if on { "unblock" } else { "block" }, "wlan"]),
        quiet.clone(),
    );
    let bt = round_toggle(
        "bluetooth-symbolic",
        |on| run("rfkill", &[if on { "unblock" } else { "block" }, "bluetooth"]),
        quiet.clone(),
    );
    let plane = round_toggle(
        "airplane-mode-symbolic",
        |on| run("rfkill", &[if on { "block" } else { "unblock" }, "all"]),
        quiet.clone(),
    );
    let rotate = round_toggle(
        "object-rotate-right-symbolic",
        |on| {
            // ponytail: monitor and scale hardcoded for the OnePlus 12 panel
            let t = if on { 3 } else { 0 };
            hypr(&["eval", &format!(
                r#"hl.monitor({{ output = "{MONITOR}", mode = "preferred", position = "auto", scale = 3, transform = {t} }})"#
            )]);
        },
        quiet.clone(),
    );
    let conn = gtk::Grid::builder()
        .row_homogeneous(true)
        .column_homogeneous(true)
        .css_classes(["glass", "tile"])
        .build();
    conn.attach(&wifi, 0, 0, 1, 1);
    conn.attach(&bt, 1, 0, 1, 1);
    conn.attach(&plane, 0, 1, 1, 1);
    conn.attach(&rotate, 1, 1, 1, 1);

    let (bright_box, bright) = pill_slider("display-brightness-symbolic");
    bright.set_range(1.0, 100.0);
    let q = quiet.clone();
    bright.connect_value_changed(move |s| {
        if !q.get() {
            run("brightnessctl", &["-q", "set", &format!("{}%", s.value().round())]);
        }
    });

    let (glass_box, glass_s) = pill_slider("weather-fog-symbolic");
    glass_s.set_value(glass_t * 100.0);
    let p = glass.clone();
    glass_s.connect_value_changed(move |s| {
        let t = s.value() / 100.0;
        apply_glass(&p, t);
        let path = glass_path();
        let _ = fs::create_dir_all(path.parent().unwrap());
        let _ = fs::write(path, format!("{t:.2}"));
    });

    let batt_pct = label("", "tile-big");
    batt_pct.set_halign(gtk::Align::Start);
    let batt_sub = label("", "tile-sub");
    batt_sub.set_halign(gtk::Align::Start);
    let batt = boxed(gtk::Orientation::Vertical, 2, &["glass", "tile", "wide"]);
    batt.set_valign(gtk::Align::Fill);
    let batt_title = label("Аккумулятор", "tile-sub");
    batt_title.set_halign(gtk::Align::Start);
    batt.append(&batt_title);
    batt.append(&batt_pct);
    batt.append(&batt_sub);

    grid.attach(&conn, 0, 0, 2, 2);
    grid.attach(&bright_box, 2, 0, 1, 2);
    grid.attach(&glass_box, 3, 0, 1, 2);
    grid.attach(&batt, 0, 2, 4, 1);

    let refresh = move || {
        quiet.set(true);
        wifi.set_active(!rfkill_blocked("wlan"));
        bt.set_active(!rfkill_blocked("bluetooth"));
        plane.set_active(rfkill_blocked("all"));
        if let Some(b) = backlight_percent() {
            bright.set_value(b);
        }
        match battery() {
            Some((cap, charging)) => {
                batt_pct.set_label(&format!("{cap}%"));
                batt_sub.set_label(if charging { "Заряжается" } else { "От батареи" });
            }
            None => {
                batt_pct.set_label("—");
                batt_sub.set_label("");
            }
        }
        quiet.set(false);
    };
    (grid, Box::new(refresh))
}

// ---------------------------------------------------------------- switcher

fn open_switcher() {
    with_ui(|u| {
        while let Some(c) = u.cards.first_child() {
            u.cards.remove(&c);
        }
        let clients: Vec<serde_json::Value> = hypr(&["clients", "-j"])
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        let mut n = 0;
        for c in clients.iter().filter(|c| c["workspace"]["id"].as_i64().unwrap_or(0) > 0) {
            u.cards.append(&card(c, &u.cards));
            n += 1;
        }
        if n == 0 {
            u.cards.append(&label("Нет открытых приложений", "empty"));
        }
        u.control.hide();
        u.switcher.show();
    });
}

fn card(c: &serde_json::Value, cards: &gtk::Box) -> gtk::Box {
    let class = c["class"].as_str().unwrap_or_default();
    let title = c["title"].as_str().unwrap_or(class);
    let addr = format!("address:{}", c["address"].as_str().unwrap_or_default());
    let id = format!("{}.desktop", class.to_lowercase());
    let gicon = gio::AppInfo::all()
        .into_iter()
        .find(|a| a.id().is_some_and(|i| i.to_lowercase() == id))
        .and_then(|a| a.icon());

    let head = boxed(gtk::Orientation::Horizontal, 8, &[]);
    head.append(&app_icon(gicon.clone(), 24));
    let t = label(title, "card-title");
    t.set_ellipsize(pango::EllipsizeMode::End);
    t.set_max_width_chars(16);
    head.append(&t);
    let big = app_icon(gicon, 96);
    big.set_vexpand(true);
    let v = boxed(gtk::Orientation::Vertical, 10, &["glass", "card"]);
    v.append(&head);
    v.append(&big);

    let click = gtk::GestureClick::new();
    let a = addr.clone();
    click.connect_released(move |_, _, _, _| {
        dsp(&format!(r#"hl.dsp.focus({{ window = "{a}" }})"#));
        with_ui(|u| u.switcher.hide());
    });
    v.add_controller(click);
    // flick a card up to close the app
    let drag = gtk::GestureDrag::new();
    let (cards, me) = (cards.clone(), v.clone());
    drag.connect_drag_end(move |_, dx, dy| {
        if dy < -100.0 && dy.abs() > dx.abs() {
            dsp(&format!(r#"hl.dsp.window.close({{ window = "{addr}" }})"#));
            cards.remove(&me);
        }
    });
    v.add_controller(drag);
    v
}
