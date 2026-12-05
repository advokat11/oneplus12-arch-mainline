//! The shell's pictures: apps from .desktop files, and the home screen, status bar and shade
//! drawn as SVG with resvg. Coordinates are logical pixels (480 x 1056 on this phone).

use resvg::{tiny_skia, usvg};
use std::{fmt::Write, fs, path::Path, process::Command, sync::OnceLock};

pub const W: f64 = 480.0;
pub const H: f64 = 1056.0;
pub const BAR: f64 = 38.0;
const COLS: usize = 4;
const CELL_W: f64 = (W - 48.0) / COLS as f64;
const CELL_H: f64 = 100.0;
const GRID_Y: f64 = 64.0;
const TILE: f64 = 64.0;
const DOCK_H: f64 = 92.0;
const DOCK_Y: f64 = H - 18.0 - DOCK_H;
const DOCK: [&str; 4] = ["org.gnome.Calls", "sm.puri.Chatty", "glass-settings", "foot"];

pub struct App {
    pub id: String,
    pub name: String,
    pub icon: Option<String>,
    pub exec: String,
}

/// Every app a launcher should show, sorted by name.
pub fn apps() -> Vec<App> {
    let home = std::env::var("HOME").unwrap_or_default();
    let mut v: Vec<App> = Vec::new();
    for dir in [
        format!("{home}/.local/share/applications"),
        "/usr/local/share/applications".into(),
        "/usr/share/applications".into(),
    ] {
        let Ok(rd) = fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            let Some(id) = p.file_name().and_then(|n| n.to_str()).and_then(|n| n.strip_suffix(".desktop")) else {
                continue;
            };
            if v.iter().any(|a| a.id == id) {
                continue; // earlier dirs win
            }
            if let Some(a) = parse_desktop(id, &fs::read_to_string(&p).unwrap_or_default()) {
                v.push(a);
            }
        }
    }
    v.sort_by_key(|a| a.name.to_lowercase());
    v
}

fn parse_desktop(id: &str, text: &str) -> Option<App> {
    let (mut name, mut name_ru, mut icon, mut exec) = (None, None, None, None);
    let mut in_entry = false;
    for line in text.lines() {
        if line.starts_with('[') {
            in_entry = line == "[Desktop Entry]";
            continue;
        }
        let Some((k, val)) = line.split_once('=') else { continue };
        if !in_entry {
            continue;
        }
        match k.trim() {
            "Name" => name = Some(val.to_string()),
            "Name[ru]" => name_ru = Some(val.to_string()),
            "Icon" => icon = Some(val.to_string()),
            "Exec" => exec = Some(val.to_string()),
            "Type" if val != "Application" => return None,
            "NoDisplay" | "Hidden" | "Terminal" if val == "true" => return None,
            "OnlyShowIn" => return None,
            _ => {}
        }
    }
    Some(App { id: id.into(), name: name_ru.or(name)?, icon, exec: exec? })
}

/// Start an app with the field codes stripped from its Exec line.
pub fn launch(app: &App) {
    // ponytail: splits on spaces, ignoring desktop-file quoting; fine for the apps installed here
    let args: Vec<&str> = app.exec.split_whitespace().filter(|a| !a.starts_with('%')).collect();
    let Some((cmd, rest)) = args.split_first() else { return };
    let home = std::env::var("HOME").unwrap_or("/".into());
    if let Err(e) = Command::new(cmd).args(rest).current_dir(home).spawn() {
        eprintln!("launch {}: {e}", app.id);
    }
}

fn icon_path(name: &str) -> Option<String> {
    if name.starts_with('/') {
        return Some(name.into());
    }
    let cands = [
        format!("/usr/share/icons/Papirus-Dark/64x64/apps/{name}.svg"),
        format!("/usr/share/icons/Papirus/64x64/apps/{name}.svg"),
        format!("/usr/share/icons/hicolor/scalable/apps/{name}.svg"),
        format!("/usr/share/icons/hicolor/256x256/apps/{name}.png"),
        format!("/usr/share/icons/hicolor/128x128/apps/{name}.png"),
        format!("/usr/share/pixmaps/{name}.svg"),
        format!("/usr/share/pixmaps/{name}.png"),
    ];
    cands.into_iter().find(|p| Path::new(p).exists())
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn short(s: &str) -> String {
    if s.chars().count() <= 12 { s.into() } else { s.chars().take(11).collect::<String>() + "…" }
}

const WALLPAPER: &str = r##"
<defs>
 <linearGradient id="bg" x1="0.2" y1="0" x2="0.8" y2="1"><stop offset="0" stop-color="#1d2266"/><stop offset="1" stop-color="#080a20"/></linearGradient>
 <radialGradient id="g1"><stop offset="0" stop-color="#ff7a45" stop-opacity="0.95"/><stop offset="1" stop-color="#ff7a45" stop-opacity="0"/></radialGradient>
 <radialGradient id="g2"><stop offset="0" stop-color="#7c4dff" stop-opacity="0.9"/><stop offset="1" stop-color="#7c4dff" stop-opacity="0"/></radialGradient>
 <radialGradient id="g3"><stop offset="0" stop-color="#00bfb3" stop-opacity="0.85"/><stop offset="1" stop-color="#00bfb3" stop-opacity="0"/></radialGradient>
 <radialGradient id="g4"><stop offset="0" stop-color="#ff3d8b" stop-opacity="0.85"/><stop offset="1" stop-color="#ff3d8b" stop-opacity="0"/></radialGradient>
 <linearGradient id="tile" x1="0.3" y1="0" x2="0.7" y2="1"><stop offset="0" stop-color="#fff" stop-opacity="0.50"/><stop offset="1" stop-color="#fff" stop-opacity="0.14"/></linearGradient>
</defs>
<rect width="480" height="1056" fill="url(#bg)"/>
<circle cx="58" cy="148" r="300" fill="url(#g1)"/>
<circle cx="480" cy="422" r="340" fill="url(#g2)"/>
<circle cx="0" cy="845" r="320" fill="url(#g3)"/>
<circle cx="432" cy="1056" r="300" fill="url(#g4)"/>
"##;

fn tile(s: &mut String, x: f64, y: f64, app: &App) {
    let _ = write!(s, r##"<rect x="{x}" y="{y}" width="{TILE}" height="{TILE}" rx="19" fill="url(#tile)" stroke="#fff" stroke-opacity="0.25"/>"##);
    if let Some(p) = app.icon.as_deref().and_then(icon_path).or_else(|| icon_path("application-x-executable")) {
        let o = (TILE - 50.0) / 2.0;
        let _ = write!(s, r#"<image x="{}" y="{}" width="50" height="50" href="{}"/>"#, x + o, y + o, esc(&p));
    }
}

pub enum Hit {
    App(usize),
}

/// Where each app sits on the home screen, as (x, y, w, h, index into apps).
pub fn layout(apps: &[App]) -> Vec<(f64, f64, f64, f64, usize)> {
    let mut v = Vec::new();
    let dock: Vec<usize> = DOCK.iter().filter_map(|d| apps.iter().position(|a| a.id == *d)).collect();
    let grid: Vec<usize> = (0..apps.len()).filter(|i| !dock.contains(i)).take(24).collect();
    for (n, &i) in grid.iter().enumerate() {
        let (c, r) = (n % COLS, n / COLS);
        let x = 24.0 + c as f64 * CELL_W + (CELL_W - TILE) / 2.0;
        v.push((x, GRID_Y + r as f64 * CELL_H, TILE, TILE, i));
    }
    let gap = (W - 24.0 - 4.0 * TILE) / (dock.len() as f64 + 1.0);
    for (n, &i) in dock.iter().enumerate() {
        let x = 12.0 + gap + n as f64 * (TILE + gap);
        v.push((x, DOCK_Y + (DOCK_H - TILE) / 2.0, TILE, TILE, i));
    }
    v
}

pub fn hit(apps: &[App], x: f64, y: f64) -> Option<Hit> {
    layout(apps)
        .into_iter()
        .find(|&(ax, ay, w, h, _)| x >= ax - 8.0 && x < ax + w + 8.0 && y >= ay - 8.0 && y < ay + h + 22.0)
        .map(|(.., i)| Hit::App(i))
}

pub fn home_svg(apps: &[App]) -> String {
    let mut s = String::from(WALLPAPER);
    let _ = write!(s, r##"<rect x="12" y="{DOCK_Y}" width="456" height="{DOCK_H}" rx="36" fill="#fff" fill-opacity="0.16" stroke="#fff" stroke-opacity="0.28"/>"##);
    for (x, y, _, _, i) in layout(apps) {
        tile(&mut s, x, y, &apps[i]);
        if y < DOCK_Y {
            let _ = write!(
                s,
                r##"<text x="{}" y="{}" text-anchor="middle" font-family="Inter" font-size="11" font-weight="500" fill="#fff">{}</text>"##,
                x + TILE / 2.0,
                y + TILE + 16.0,
                esc(&short(&apps[i].name))
            );
        }
    }
    s
}

pub fn bar_svg(time: &str, batt: Option<(u32, bool)>) -> String {
    let mut s = format!(
        r##"<text x="34" y="26" font-family="Inter" font-size="16" font-weight="700" fill="#fff">{}</text>"##,
        esc(time)
    );
    if let Some((pct, charging)) = batt {
        let fill = if charging { "#39d98a" } else if pct <= 20 { "#ff5a4f" } else { "#fff" };
        let w = 24.0 * pct.min(100) as f64 / 100.0;
        let _ = write!(
            s,
            r##"<text x="408" y="25" text-anchor="end" font-family="Inter" font-size="12" font-weight="700" fill="#fff">{pct}%</text>
<rect x="414.5" y="13.5" width="28" height="13" rx="4" fill="none" stroke="#fff" stroke-opacity="0.55"/>
<rect x="416.5" y="15.5" width="{w}" height="9" rx="2" fill="{fill}"/>
<rect x="444" y="17.5" width="2" height="5" rx="1" fill="#fff" fill-opacity="0.55"/>"##
        );
    }
    s
}

pub fn shade_svg() -> String {
    format!(
        r##"<g filter="url(#blur)">{WALLPAPER}</g>
<defs><filter id="blur" x="0" y="0" width="1" height="1"><feGaussianBlur stdDeviation="24"/></filter></defs>
<rect width="480" height="1056" fill="#000" fill-opacity="0.30"/>
<rect x="190" y="1036" width="100" height="5" rx="2.5" fill="#fff" fill-opacity="0.9"/>"##
    )
}

fn fontdb() -> std::sync::Arc<usvg::fontdb::Database> {
    static DB: OnceLock<std::sync::Arc<usvg::fontdb::Database>> = OnceLock::new();
    DB.get_or_init(|| {
        let mut db = usvg::fontdb::Database::new();
        db.load_system_fonts();
        std::sync::Arc::new(db)
    })
    .clone()
}

/// Render an SVG body (logical 480 x 1056 coordinates) into premultiplied RGBA at `scale`.
pub fn rasterize(body: &str, w: f64, h: f64, scale: f32) -> (Vec<u8>, i32, i32) {
    let doc = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="0 0 {w} {h}">{body}</svg>"#);
    let opt = usvg::Options { fontdb: fontdb(), ..Default::default() };
    let tree = usvg::Tree::from_str(&doc, &opt).expect("bad svg");
    let (pw, ph) = ((w * scale as f64).round() as u32, (h * scale as f64).round() as u32);
    let mut pm = tiny_skia::Pixmap::new(pw, ph).unwrap();
    resvg::render(&tree, tiny_skia::Transform::from_scale(scale, scale), &mut pm.as_mut());
    (pm.take(), pw as i32, ph as i32)
}

pub fn clock() -> String {
    Command::new("date")
        .arg("+%H:%M")
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default()
}

fn read(p: impl AsRef<Path>) -> String {
    fs::read_to_string(p).unwrap_or_default().trim().to_string()
}

pub fn battery() -> Option<(u32, bool)> {
    fs::read_dir("/sys/class/power_supply").ok()?.flatten().find_map(|e| {
        let p = e.path();
        (read(p.join("type")) == "Battery").then(|| {
            let cap = read(p.join("capacity")).parse().ok()?;
            Some((cap, read(p.join("status")) == "Charging"))
        })?
    })
}

/// GLASS_DUMP=dir: write the shell's pictures as PNG, to look at them without the phone.
pub fn dump(dir: &str, name: &str, (px, w, h): &(Vec<u8>, i32, i32)) {
    let size = tiny_skia::IntSize::from_wh(*w as u32, *h as u32).unwrap();
    let pm = tiny_skia::Pixmap::from_vec(px.clone(), size).unwrap();
    let _ = pm.save_png(format!("{dir}/{name}.png"));
}
