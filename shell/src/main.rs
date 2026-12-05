//! glass-shell: a phone shell for Hyprland in a translucent "glass" style.
//!
//! Every piece is a layer-shell surface: wallpaper (background), home screen
//! (bottom), status bar and home bar (top/overlay), and sheets that slide or
//! fade in on the overlay layer: cover screen, control center, app switcher,
//! power menu, settings.
//! The blur behind the glass comes from Hyprland layer rules (see hyprland.conf).
//!
//! `glass-shell [cover|home|control|switcher|power|settings]` talks to the running instance.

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
    "org.gnome.Calls.desktop",
    "sm.puri.Chatty.desktop",
    "glass-settings.desktop",
    "foot.desktop",
];
/// the shell's own settings page, shown as a sheet instead of a separate app
const SETTINGS_APP: &str = "glass-settings.desktop";
/// workspace that is kept empty so the home screen shows through
const HOME_WS: u32 = 1;
const MONITOR: &str = "DSI-1";

struct Ui {
    cover: Sheet,
    control: Sheet,
    switcher: Sheet,
    power: Sheet,
    settings: Sheet,
    cards: gtk::Box,
    refresh_control: Box<dyn Fn()>,
    refresh_settings: Box<dyn Fn()>,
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
                if !u.power.is_open() {
                    u.cover.show()
                }
            }),
            Some("home") => go_home(),
            Some("control") => open_control(),
            Some("switcher") => open_switcher(),
            Some("power") => with_ui(|u| u.power.show()),
            Some("settings") => open_settings(),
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
    let cover = Sheet::new(app, "glass-cover", Motion::Slide, &cover_view, false, true);
    let (panel, refresh_control) = control_panel(&glass, t);
    let control = Sheet::new(app, "glass-control", Motion::Slide, &panel, true, true);
    let cards = boxed(gtk::Orientation::Horizontal, 18, &["cards"]);
    cards.set_halign(gtk::Align::Center);
    let scroll = gtk::ScrolledWindow::builder()
        .child(&cards)
        .vscrollbar_policy(gtk::PolicyType::Never)
        .valign(gtk::Align::Center)
        .build();
    let switcher = Sheet::new(app, "glass-switcher", Motion::Fade, &scroll, true, false);
    let power = Sheet::new(app, "glass-power", Motion::Fade, &power_menu(), true, false);
    let (page, refresh_settings) = settings_page();
    let settings = Sheet::new(app, "glass-settings", Motion::Fade, &page, false, false);

    UI.with(|c| {
        let _ = c.set(Ui { cover, control, switcher, power, settings, cards, refresh_control, refresh_settings });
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

#[derive(Clone, Copy, PartialEq)]
enum Motion {
    /// slides down from the top edge
    Slide,
    Fade,
}

/// An overlay surface whose content slides or fades in and out.
///
/// The position is set per frame from the frame clock, so animations run at
/// the panel rate (120 Hz) and a drag can move the sheet with the finger.
/// Moving the content only changes its allocation offset, not its size, so
/// GTK redraws it without a new layout.
#[derive(Clone)]
struct Sheet(Rc<SheetInner>);

struct SheetInner {
    win: gtk::ApplicationWindow,
    root: gtk::Overlay,
    back: gtk::Box,
    content: gtk::Widget,
    motion: Motion,
    /// 0 = hidden, 1 = shown
    p: Cell<f64>,
    /// running animation: from, to, start time (µs, frame clock; 0 = not started)
    anim: Cell<(f64, f64, i64)>,
    tick: std::cell::RefCell<Option<gtk::TickCallbackId>>,
}

/// velocity (px/s) beyond which a released drag counts as a flick
const FLICK: f64 = 600.0;

impl Sheet {
    fn new(
        app: &gtk::Application,
        ns: &str,
        motion: Motion,
        content: &impl IsA<gtk::Widget>,
        dim: bool,
        swipe_up_closes: bool,
    ) -> Self {
        let win = surface(app, ns, Layer::Overlay, &FULL);
        win.set_exclusive_zone(-1);
        let root = gtk::Overlay::new();
        let back = gtk::Box::new(gtk::Orientation::Vertical, 0);
        if dim {
            back.add_css_class("dim");
        }
        root.set_child(Some(&back));
        root.add_overlay(content);
        win.set_child(Some(&root));
        let sheet = Sheet(Rc::new(SheetInner {
            win,
            root: root.clone(),
            back,
            content: content.clone().upcast(),
            motion,
            p: Cell::new(0.0),
            anim: Cell::new((0.0, 0.0, 0)),
            tick: Default::default(),
        }));

        if motion == Motion::Slide {
            let s = sheet.clone();
            root.connect_get_child_position(move |ov, child| {
                if *child != s.0.content {
                    return None;
                }
                let y = -((1.0 - s.0.p.get()) * s.travel()).round() as i32;
                Some(gtk::gdk::Rectangle::new(0, y, ov.width(), ov.height()))
            });
        }
        if dim {
            // a tap outside the content closes the sheet
            let click = gtk::GestureClick::new();
            let s = sheet.clone();
            click.connect_released(move |g, _, x, y| {
                let content = &s.0.content;
                let hit = g.widget().and_then(|r| r.pick(x, y, gtk::PickFlags::DEFAULT));
                if !hit.is_some_and(|w| w == *content || w.is_ancestor(content)) {
                    s.hide();
                }
            });
            root.add_controller(click);
        }
        if swipe_up_closes {
            // the sheet follows the finger up and closes or springs back on release
            let drag = gtk::GestureDrag::new();
            let track = Rc::new(Tracker::default());
            let t = track.clone();
            drag.connect_drag_begin(move |_, _, _| t.reset());
            let (s, t) = (sheet.clone(), track.clone());
            drag.connect_drag_update(move |_, _, dy| {
                t.add(dy);
                if dy < 0.0 {
                    s.drag_to(1.0 + dy / s.travel());
                }
            });
            let s = sheet.clone();
            drag.connect_drag_end(move |_, _, dy| {
                if dy >= 0.0 {
                    return;
                }
                let v = track.velocity();
                if v < -FLICK || (v < FLICK && s.0.p.get() < 0.6) {
                    s.hide();
                } else {
                    s.show();
                }
            });
            root.add_controller(drag);
        }
        sheet
    }

    /// distance the content moves between hidden and shown
    fn travel(&self) -> f64 {
        let (root, c) = (&self.0.root, &self.0.content);
        let h = root.height().max(1) as f64;
        if c.compute_expand(gtk::Orientation::Vertical) {
            return h;
        }
        let (_, nat, _, _) = c.measure(gtk::Orientation::Vertical, root.width());
        (nat as f64).clamp(1.0, h)
    }

    fn set_p(&self, p: f64) {
        let i = &self.0;
        i.p.set(p);
        i.back.set_opacity(p);
        match i.motion {
            Motion::Slide => i.root.queue_allocate(),
            Motion::Fade => i.content.set_opacity(p),
        }
    }

    fn stop(&self) {
        if let Some(id) = self.0.tick.borrow_mut().take() {
            id.remove();
        }
    }

    /// put the sheet where the finger is (0..1), without animation
    fn drag_to(&self, p: f64) {
        self.stop();
        self.0.win.set_visible(true);
        self.set_p(p.clamp(0.0, 1.0));
    }

    fn animate_to(&self, to: f64) {
        self.stop();
        let i = &self.0;
        if to > 0.0 {
            i.win.set_visible(true);
        }
        i.anim.set((i.p.get(), to, 0));
        let s = self.clone();
        let fps = std::env::var_os("GLASS_FPS").is_some();
        let frames = Cell::new(0u32);
        let id = i.root.add_tick_callback(move |_, clock| {
            let now = clock.frame_time();
            let (from, to, mut t0) = s.0.anim.get();
            if t0 == 0 {
                t0 = now;
                s.0.anim.set((from, to, t0));
            }
            frames.set(frames.get() + 1);
            // 300 ms for a full open, less for the rest of a dragged one
            let dur = (300_000.0 * (to - from).abs()).max(120_000.0);
            let x = ((now - t0) as f64 / dur).min(1.0);
            let ease = 1.0 - (1.0 - x).powi(3);
            s.set_p(from + (to - from) * ease);
            if x < 1.0 {
                return glib::ControlFlow::Continue;
            }
            if fps {
                let secs = (now - t0) as f64 / 1e6;
                eprintln!("sheet animation: {} frames in {secs:.3} s = {:.0} fps", frames.get(), frames.get() as f64 / secs.max(1e-3));
            }
            if to == 0.0 {
                s.0.win.set_visible(false);
            }
            s.0.tick.borrow_mut().take();
            glib::ControlFlow::Break
        });
        *i.tick.borrow_mut() = Some(id);
    }

    fn show(&self) {
        self.animate_to(1.0);
    }
    fn hide(&self) {
        if self.0.win.is_visible() {
            self.animate_to(0.0);
        }
    }
    fn is_open(&self) -> bool {
        self.0.win.is_visible()
    }
}

/// finger speed along one axis from the last drag updates
#[derive(Default)]
struct Tracker(Cell<[(f64, i64); 2]>);

impl Tracker {
    fn reset(&self) {
        self.0.set(Default::default());
    }
    fn add(&self, pos: f64) {
        let [_, last] = self.0.get();
        self.0.set([last, (pos, glib::monotonic_time())]);
    }
    /// px per second
    fn velocity(&self) -> f64 {
        let [(p0, t0), (p1, t1)] = self.0.get();
        if t0 == 0 || t1 <= t0 {
            return 0.0;
        }
        (p1 - p0) / ((t1 - t0) as f64 / 1e6)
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

fn backlight() -> Option<PathBuf> {
    Some(fs::read_dir("/sys/class/backlight").ok()?.flatten().next()?.path())
}

fn backlight_percent() -> Option<f64> {
    let p = backlight()?;
    let cur: f64 = read(p.join("brightness")).parse().ok()?;
    let max: f64 = read(p.join("max_brightness")).parse().ok()?;
    Some(cur * 100.0 / max)
}

/// written straight to sysfs (group video, see backlight.rules): spawning
/// brightnessctl for every slider step stalled the UI thread
fn set_backlight(pct: f64) {
    let Some(p) = backlight() else { return };
    let max: f64 = read(p.join("max_brightness")).parse().unwrap_or(0.0);
    let v = (pct * max / 100.0).round().max(1.0);
    if let Err(e) = fs::write(p.join("brightness"), format!("{v}")) {
        eprintln!("backlight: {e}");
    }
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
    if a.id().as_deref() == Some(SETTINGS_APP) {
        return open_settings();
    }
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

    // pull the bar down: the control center follows the finger; or tap it
    let drag = gtk::GestureDrag::new();
    let track = Rc::new(Tracker::default());
    let t = track.clone();
    drag.connect_drag_begin(move |_, _, _| t.reset());
    let t = track.clone();
    drag.connect_drag_update(move |_, _, dy| {
        t.add(dy);
        with_ui(|u| {
            if dy > 0.0 {
                if !u.control.is_open() {
                    (u.refresh_control)();
                }
                u.control.drag_to(dy / u.control.travel());
            }
        });
    });
    drag.connect_drag_end(move |_, _, dy| {
        if dy <= 0.0 {
            return;
        }
        let v = track.velocity();
        with_ui(|u| {
            if v > FLICK || (v > -FLICK && u.control.0.p.get() > 0.35) {
                u.control.show();
            } else {
                u.control.hide();
            }
        });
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
        u.settings.hide();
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

// ---------------------------------------------------------------- settings

fn open_settings() {
    with_ui(|u| {
        (u.refresh_settings)();
        u.control.hide();
        u.settings.show();
    });
}

/// a titled glass group of rows
fn group(title: &str, rows: &[gtk::Widget]) -> gtk::Box {
    let v = boxed(gtk::Orientation::Vertical, 6, &[]);
    let t = label(title, "group-title");
    t.set_halign(gtk::Align::Start);
    v.append(&t);
    let g = boxed(gtk::Orientation::Vertical, 0, &["glass", "group"]);
    for (i, r) in rows.iter().enumerate() {
        if i > 0 {
            g.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        }
        g.append(r);
    }
    v.append(&g);
    v
}

fn row(name: &str, end: &impl IsA<gtk::Widget>) -> gtk::Widget {
    let r = boxed(gtk::Orientation::Horizontal, 12, &["row"]);
    let l = label(name, "row-name");
    l.set_hexpand(true);
    l.set_halign(gtk::Align::Start);
    r.append(&l);
    end.set_valign(gtk::Align::Center);
    r.append(end);
    r.upcast()
}

fn value() -> gtk::Label {
    let l = label("", "row-value");
    l.set_ellipsize(pango::EllipsizeMode::End);
    l.set_max_width_chars(22);
    l
}

fn switch(on_change: impl Fn(bool) + 'static, quiet: Rc<Cell<bool>>) -> gtk::Switch {
    let s = gtk::Switch::new();
    s.connect_active_notify(move |s| {
        if !quiet.get() {
            on_change(s.is_active());
        }
    });
    s
}

/// network iwd is connected to, if any
fn wifi_network() -> Option<String> {
    let out = Command::new("iwctl").args(["station", "wlan0", "show"]).output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let line = text.lines().find(|l| l.contains("Connected network"))?;
    // iwctl colours its output: drop escape sequences, then the label
    let mut clean = String::new();
    let mut esc = false;
    for c in line.chars() {
        match (esc, c) {
            (false, '\u{1b}') => esc = true,
            (true, 'm') => esc = false,
            (false, c) => clean.push(c),
            _ => {}
        }
    }
    Some(clean.replace("Connected network", "").trim().to_string()).filter(|s| !s.is_empty())
}

fn settings_page() -> (gtk::Box, Box<dyn Fn()>) {
    let quiet = Rc::new(Cell::new(false));

    let bright = gtk::Scale::with_range(gtk::Orientation::Horizontal, 1.0, 100.0, 1.0);
    bright.set_hexpand(true);
    bright.set_draw_value(false);
    let q = quiet.clone();
    bright.connect_value_changed(move |s| {
        if !q.get() {
            set_backlight(s.value());
        }
    });
    let bright_row = boxed(gtk::Orientation::Horizontal, 12, &["row"]);
    bright_row.append(&gtk::Image::from_icon_name("display-brightness-symbolic"));
    bright_row.append(&bright);

    let wifi = switch(|on| run("rfkill", &[if on { "unblock" } else { "block" }, "wlan"]), quiet.clone());
    let net = value();
    let bt = switch(|on| run("rfkill", &[if on { "unblock" } else { "block" }, "bluetooth"]), quiet.clone());
    let plane = switch(|on| run("rfkill", &[if on { "block" } else { "unblock" }, "all"]), quiet.clone());
    let sound = value();
    let charge = value();
    let state = value();
    let (model, os, kernel, mem, disk) = (value(), value(), value(), value(), value());

    let list = boxed(gtk::Orientation::Vertical, 22, &["settings-list"]);
    list.append(&group("Экран", &[bright_row.upcast()]));
    list.append(&group(
        "Сеть",
        &[row("Wi-Fi", &wifi), row("Подключено к", &net), row("Bluetooth", &bt), row("Авиарежим", &plane)],
    ));
    list.append(&group("Звук", &[row("Звуковая карта", &sound)]));
    list.append(&group("Аккумулятор", &[row("Заряд", &charge), row("Состояние", &state)]));
    list.append(&group(
        "Об устройстве",
        &[row("Модель", &model), row("Система", &os), row("Ядро", &kernel), row("Память", &mem), row("Хранилище", &disk)],
    ));
    let scroll = gtk::ScrolledWindow::builder()
        .child(&list)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .build();

    let title = label("Настройки", "settings-title");
    title.set_hexpand(true);
    title.set_halign(gtk::Align::Start);
    let done = gtk::Button::builder().label("Готово").css_classes(["flat", "done"]).build();
    done.connect_clicked(|_| with_ui(|u| u.settings.hide()));
    let head = boxed(gtk::Orientation::Horizontal, 0, &["settings-head"]);
    head.append(&title);
    head.append(&done);

    let page = boxed(gtk::Orientation::Vertical, 0, &["wallpaper", "settings"]);
    page.set_vexpand(true);
    page.append(&head);
    page.append(&scroll);

    let refresh = move || {
        quiet.set(true);
        if let Some(b) = backlight_percent() {
            bright.set_value(b);
        }
        wifi.set_active(!rfkill_blocked("wlan"));
        bt.set_active(!rfkill_blocked("bluetooth"));
        plane.set_active(rfkill_blocked("all"));
        net.set_label(&wifi_network().unwrap_or_else(|| "—".into()));
        let cards = read("/proc/asound/cards");
        sound.set_label(if cards.is_empty() || cards.contains("no soundcards") {
            "нет драйвера"
        } else {
            "есть"
        });
        match battery() {
            Some((cap, charging)) => {
                charge.set_label(&format!("{cap}%"));
                state.set_label(if charging { "Заряжается" } else { "От батареи" });
            }
            None => charge.set_label("—"),
        }
        model.set_label(read("/sys/firmware/devicetree/base/model").trim_end_matches('\0'));
        let pretty = read("/etc/os-release")
            .lines()
            .find_map(|l| l.strip_prefix("PRETTY_NAME=").map(|v| v.trim_matches('"').to_string()))
            .unwrap_or_default();
        os.set_label(&pretty);
        kernel.set_label(&read("/proc/sys/kernel/osrelease"));
        let kb: f64 = read("/proc/meminfo")
            .lines()
            .find_map(|l| l.strip_prefix("MemTotal:"))
            .and_then(|v| v.trim().trim_end_matches("kB").trim().parse().ok())
            .unwrap_or(0.0);
        mem.set_label(&format!("{:.0} ГБ", kb / 1024.0 / 1024.0));
        // "avail size" of the root filesystem
        let df = Command::new("df").args(["-h", "--output=avail,size", "/"]).output();
        let df = df.map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
        let parts: Vec<&str> = df.lines().nth(1).unwrap_or_default().split_whitespace().collect();
        disk.set_label(&match parts[..] {
            [avail, size] => format!("свободно {avail} из {size}"),
            _ => "—".into(),
        });
        quiet.set(false);
    };
    (page, Box::new(refresh))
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
            set_backlight(s.value());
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
