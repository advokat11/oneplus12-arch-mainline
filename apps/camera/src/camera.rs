//! Camera preview: sensor -> csiphyN -> csid0 -> vfe0 rdi0, RAW10.
//!
//! A thread reads frames from `v4l2-ctl --stream-to=-`, debayers them to a
//! portrait PW x PH XRGB8888 preview (2x2 bins, 8 MSBs), meters exposure and
//! grey-world white balance, runs a contrast AF sweep on request and saves
//! photos. Controls go through `v4l2-ctl -c` on the sensor and lens subdevs.

use smithay_client_toolkit::reexports::calloop::channel::{self, Channel};
use std::io::Read;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;

pub struct Sensor {
    entity: &'static str,
    phy: &'static str,
    lens: Option<&'static str>,
    w: usize,
    h: usize,
    /// frame length for 30 fps: the table's lines times 8 (240 fps) or 4 (120 fps)
    fll: i64,
    /// highest analogue gain code
    gain_max: i64,
    /// mounted the other way round (rotation 270): preview mirrored like a selfie
    front: bool,
    /// OmniVision: GBRG Bayer order, gain code 256 * gain. Sony: RGGB, code
    /// base - base / gain with gain_max at 16x.
    ov: bool,
}

pub static SENSORS: [Sensor; 4] = [
    Sensor { entity: "lyt808 1-001a", phy: "msm_csiphy1", lens: Some("ak7375 1-000c"), w: 2048, h: 1152, fll: 1212 * 8, gain_max: 15360, front: false, ov: false },
    Sensor { entity: "lyt808 0-001a", phy: "msm_csiphy2", lens: None, w: 1920, h: 1080, fll: 1142 * 8, gain_max: 960, front: false, ov: false },
    Sensor { entity: "lyt808 2-0010", phy: "msm_csiphy0", lens: None, w: 1920, h: 1080, fll: 1428 * 8, gain_max: 0xf80, front: false, ov: true },
    Sensor { entity: "lyt808 4-0010", phy: "msm_csiphy4", lens: None, w: 1920, h: 1080, fll: 1302 * 4, gain_max: 960, front: true, ov: false },
];

/// preview size, portrait 9:16: 480 logical wide at buffer scale 2
pub const PW: i32 = 960;
pub const PH: i32 = 1706;

const BLACK: f32 = 64.0;
const WHITE: f32 = 1023.0 - BLACK;
const SETTLE: u32 = 4; // frames until a control change shows

pub enum Cmd {
    Focus,
    Shoot(String),
}

pub struct Camera {
    child: Child,
    pub cmd: mpsc::Sender<Cmd>,
}

impl Drop for Camera {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn run(args: &[&str]) -> Result<String, String> {
    let o = Command::new(args[0]).args(&args[1..]).output().map_err(|e| format!("{}: {e}", args[0]))?;
    if !o.status.success() {
        return Err(format!("{:?}: {}", args, String::from_utf8_lossy(&o.stderr).trim()));
    }
    Ok(String::from_utf8_lossy(&o.stdout).trim().to_string())
}

fn ent(name: &str) -> Result<String, String> {
    run(&["media-ctl", "-d", "/dev/media0", "-e", name])
}

fn set(dev: &str, ctrls: &str) {
    if let Err(e) = run(&["v4l2-ctl", "-d", dev, "-c", ctrls]) {
        eprintln!("camera: {e}");
    }
}

/// Start streaming from `SENSORS[idx]`; preview frames arrive on the returned channel.
pub fn start(idx: usize) -> Result<(Camera, Channel<Vec<u8>>), String> {
    let c = &SENSORS[idx];
    let (w, h) = (c.w, c.h);
    let m = ["media-ctl", "-d", "/dev/media0"];
    run(&[m[0], m[1], m[2], "-r"])?;
    run(&[m[0], m[1], m[2], "-l", &format!(r#""{}":1->"msm_csid0":0[1],"msm_csid0":1->"msm_vfe0_rdi0":0[1]"#, c.phy)])?;
    let (code, fourcc) = if c.ov { ("SGBRG10_1X10", "pGAA") } else { ("SRGGB10_1X10", "pRAA") };
    let f = format!("{code}/{w}x{h} field:none");
    let pads = [format!(r#""{}":0"#, c.entity), format!(r#""{}":0"#, c.phy), r#""msm_csid0":0"#.into(), r#""msm_csid0":1"#.into(), r#""msm_vfe0_rdi0":0"#.into()];
    let fmts: Vec<String> = pads.iter().map(|p| format!("{p}[fmt:{f}]")).collect();
    run(&[m[0], m[1], m[2], "-V", &fmts.join(",")])?;
    let sensor = ent(c.entity)?;
    let lens = c.lens.map(ent).transpose()?;
    set(&sensor, &format!("vertical_blanking={}", c.fll - h as i64));

    let mut child = Command::new("v4l2-ctl")
        .args(["-d", &ent("msm_vfe0_video0")?, &format!("--set-fmt-video=width={w},height={h},pixelformat={fourcc}")])
        .args(["--stream-mmap", "--stream-count=0", "--stream-to=-"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("v4l2-ctl: {e}"))?;
    let out = child.stdout.take().unwrap();
    let (tx, rx) = channel::channel();
    let (ctx, crx) = mpsc::channel();
    std::thread::spawn(move || Loop::new(c, sensor, lens).run(out, tx, crx));
    Ok((Camera { child, cmd: ctx }, rx))
}

struct Loop {
    c: &'static Sensor,
    stride: usize,
    /// rows used: GBRG frames start one row down, where they read RGGB
    h: usize,
    skip: usize,
    sensor: String,
    lens: Option<String>,
    exp: i64,
    gain: i64,
    wb: [f32; 3],
    wait: u32,
    /// focus sweep: positions still to try, best so far
    af: Vec<i64>,
    af_best: (f64, i64),
    af_fine: bool,
}

impl Loop {
    fn new(c: &'static Sensor, sensor: String, lens: Option<String>) -> Self {
        let stride = c.w * 10 / 8;
        let gain = if c.ov { 256 } else { 0 };
        let (h, skip) = if c.ov { (c.h - 2, stride) } else { (c.h, 0) };
        Loop { c, stride, h, skip, sensor, lens, exp: 1000, gain, wb: [1.0; 3], wait: 0, af: vec![], af_best: (-1.0, 0), af_fine: false }
    }

    fn run(mut self, mut out: impl Read, tx: channel::Sender<Vec<u8>>, cmd: mpsc::Receiver<Cmd>) {
        let mut raw = vec![0u8; self.stride * self.c.h];
        let mut n = 0u32;
        while out.read_exact(&mut raw).is_ok() {
            n += 1;
            let raw = &raw[self.skip..];
            if tx.send(self.preview(raw)).is_err() {
                return;
            }
            while let Ok(c) = cmd.try_recv() {
                match c {
                    Cmd::Focus => self.start_af(),
                    Cmd::Shoot(path) => self.shoot(raw, &path),
                }
            }
            if n == 20 {
                self.start_af(); // once exposure has settled
            }
            if self.wait > 0 {
                self.wait -= 1;
            } else if !self.af.is_empty() {
                self.step_af(raw);
            } else {
                self.meter(raw);
            }
        }
        eprintln!("camera: stream ended");
    }

    /// High byte of each pixel: 8 MSBs of the 10-bit value.
    fn px(&self, raw: &[u8], x: usize, y: usize) -> f32 {
        raw[y * self.stride + x / 4 * 5 + x % 4] as f32 * 4.0
    }

    fn meter(&mut self, raw: &[u8]) {
        let (w, h) = (self.c.w, self.h);
        let (mut s, mut cnt) = ([0f32; 3], 0f32);
        // start on an even row and column: an R pixel of the RGGB quad
        for y in (h / 8 & !1..h * 7 / 8).step_by(16) {
            for x in (w / 8 & !1..w * 7 / 8).step_by(16) {
                s[0] += self.px(raw, x, y) - BLACK;
                s[1] += self.px(raw, x + 1, y) - BLACK;
                s[2] += self.px(raw, x + 1, y + 1) - BLACK;
                cnt += 1.0;
            }
        }
        let m = s.map(|v| (v / cnt).max(0.5));
        self.wb = [m[1] / m[0], 1.0, m[1] / m[2]];
        let ratio = (0.18 * WHITE / m[1]).clamp(0.5, 2.0) as f64;
        if (0.85..1.18).contains(&ratio) {
            return;
        }
        let base = (self.c.gain_max * 16 / 15) as f64;
        let again = |code: i64| if self.c.ov { code as f64 / 256.0 } else { base / (base - code as f64) };
        let total = self.exp as f64 * again(self.gain) * ratio;
        let exp = (total as i64).clamp(8, self.c.fll - 48);
        let again = (total / exp as f64).max(1.0);
        let gain = if self.c.ov { (again * 256.0) as i64 } else { (base - base / again) as i64 }.min(self.c.gain_max);
        if (exp, gain) != (self.exp, self.gain) {
            (self.exp, self.gain) = (exp, gain);
            set(&self.sensor, &format!("exposure={exp},analogue_gain={gain}"));
            self.wait = SETTLE;
        }
    }

    fn start_af(&mut self) {
        if self.lens.is_none() {
            return;
        }
        self.af = (0..4096).step_by(256).collect();
        self.af.reverse();
        self.af_best = (-1.0, 0);
        self.af_fine = false;
        self.move_lens();
    }

    fn move_lens(&mut self) {
        if let (Some(&p), Some(lens)) = (self.af.last(), &self.lens) {
            set(lens, &format!("focus_absolute={p}"));
            self.wait = SETTLE;
        }
    }

    fn step_af(&mut self, raw: &[u8]) {
        let pos = self.af.pop().unwrap();
        let s = self.sharpness(raw);
        if s > self.af_best.0 {
            self.af_best = (s, pos);
        }
        if self.af.is_empty() && !self.af_fine {
            let b = self.af_best.1;
            self.af = ((b - 256).max(0)..=(b + 256).min(4095)).step_by(64).collect();
            self.af.reverse();
            self.af_fine = true;
        }
        if self.af.is_empty() {
            if let Some(lens) = &self.lens {
                set(lens, &format!("focus_absolute={}", self.af_best.1));
            }
            eprintln!("camera: focus {}", self.af_best.1);
            self.wait = SETTLE;
        } else {
            self.move_lens();
        }
    }

    fn lut(&self, scale: f32) -> [[u8; 256]; 3] {
        let mut l = [[0u8; 256]; 3];
        for c in 0..3 {
            for (i, v) in l[c].iter_mut().enumerate() {
                let lin = ((i as f32 * 4.0 - BLACK) * self.wb[c] * scale / WHITE).clamp(0.0, 1.0);
                *v = (lin.powf(1.0 / 2.2) * 255.0) as u8;
            }
        }
        l
    }

    /// 2x2 bins rotated a quarter turn clockwise (the rear sensors are mounted
    /// sideways), nearest-sampled to the preview size. The front sensor is
    /// mounted the other way: counter-clockwise, then mirrored.
    fn preview(&self, raw: &[u8]) -> Vec<u8> {
        let l = self.lut(1.0);
        let (pw, ph, st) = (PW as usize, PH as usize, self.stride);
        let mut px = vec![255u8; pw * ph * 4];
        let flip = self.c.front;
        let qxs: Vec<usize> = (0..ph).map(|y| if flip { ph - 1 - y } else { y } * self.c.w / 2 / ph).collect();
        for ox in 0..pw {
            let qy = (pw - 1 - ox) * self.h / 2 / pw;
            let r0 = &raw[2 * qy * st..][..st];
            let r1 = &raw[(2 * qy + 1) * st..][..st];
            for (qxi, &qx) in qxs.iter().enumerate() {
                let o = qx / 2 * 5 + (qx % 2) * 2;
                let g = ((r0[o + 1] as u16 + r1[o] as u16) / 2) as usize;
                let d = (qxi * pw + ox) * 4;
                // XRGB8888 is B, G, R, X in memory
                px[d] = l[2][r1[o + 1] as usize];
                px[d + 1] = l[1][g];
                px[d + 2] = l[0][r0[o] as usize];
            }
        }
        px
    }

    /// Full 10-bit half resolution, same pipeline as the preview, saved as PNG.
    fn shoot(&self, raw: &[u8], path: &str) {
        let full = |r: &[u8], x: usize| -> f32 {
            let b = x / 4 * 5;
            (((r[b + x % 4] as u16) << 2) | ((r[b + 4] as u16 >> (2 * (x % 4))) & 3)) as f32
        };
        let (w, h, st) = (self.c.w, self.h, self.stride);
        let (pw, ph) = (h / 2, w / 2);
        let mut px = vec![255u8; pw * ph * 4];
        let ch = |v: f32, c: usize| ((((v - BLACK) * self.wb[c]) / WHITE).clamp(0.0, 1.0).powf(1.0 / 2.2) * 255.0) as u8;
        for qy in 0..h / 2 {
            let r0 = &raw[2 * qy * st..][..st];
            let r1 = &raw[(2 * qy + 1) * st..][..st];
            for qx in 0..w / 2 {
                let d = if self.c.front { ((ph - 1 - qx) * pw + qy) * 4 } else { (qx * pw + pw - 1 - qy) * 4 };
                px[d] = ch(full(r0, 2 * qx), 0);
                px[d + 1] = ch((full(r0, 2 * qx + 1) + full(r1, 2 * qx)) / 2.0, 1);
                px[d + 2] = ch(full(r1, 2 * qx + 1), 2);
            }
        }
        let size = tiny_skia::IntSize::from_wh(pw as u32, ph as u32).unwrap();
        match tiny_skia::Pixmap::from_vec(px, size).unwrap().save_png(path) {
            Ok(()) => eprintln!("camera: saved {path}"),
            Err(e) => eprintln!("camera: {path}: {e}"),
        }
    }
}

impl Loop {
    /// Laplacian energy of green in the middle of the frame.
    fn sharpness(&self, raw: &[u8]) -> f64 {
        let (w, h) = (self.c.w, self.h);
        let g = |x: usize, y: usize| self.px(raw, 2 * x + 1, 2 * y) as f64;
        let mut s = 0.0;
        for y in (h / 2 * 3 / 8..h / 2 * 5 / 8).step_by(2) {
            for x in (w / 2 * 3 / 8..w / 2 * 5 / 8).step_by(2) {
                let l = 4.0 * g(x, y) - g(x - 1, y) - g(x + 1, y) - g(x, y - 1) - g(x, y + 1);
                s += l * l;
            }
        }
        s
    }
}
