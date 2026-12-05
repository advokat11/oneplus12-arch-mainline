//! Main camera preview: lyt808 -> csiphy1 -> csid0 -> vfe0 rdi0, 2048x1152 RAW10.
//!
//! A thread reads frames from `v4l2-ctl --stream-to=-`, debayers them to a
//! portrait 576x1024 RGBA preview (2x2 bins, 8 MSBs), meters exposure and
//! grey-world white balance, runs a contrast AF sweep on request and saves
//! photos. Controls go through `v4l2-ctl -c` on the sensor and lens subdevs.

use resvg::tiny_skia;
use smithay::reexports::calloop::channel::{self, Channel};
use std::io::Read;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;

const W: usize = 2048;
const H: usize = 1152;
const STRIDE: usize = W * 10 / 8;
const FSIZE: usize = STRIDE * H;
/// preview size, portrait
pub const PW: i32 = (H / 2) as i32;
pub const PH: i32 = (W / 2) as i32;

const BLACK: f32 = 64.0;
const WHITE: f32 = 1023.0 - BLACK;
const FLL: i64 = 9696; // 30 fps: the 240 fps table's 1212 lines times 8
const EXP_MAX: i64 = FLL - 48;
const GAIN_MAX: i64 = 15360; // Sony code 16384 - 16384 / gain: 16x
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

/// Start streaming; preview frames arrive on the returned channel.
pub fn start() -> Result<(Camera, Channel<Vec<u8>>), String> {
    let m = ["media-ctl", "-d", "/dev/media0"];
    run(&[m[0], m[1], m[2], "-r"])?;
    run(&[m[0], m[1], m[2], "-l", r#""msm_csiphy1":1->"msm_csid0":0[1],"msm_csid0":1->"msm_vfe0_rdi0":0[1]"#])?;
    let f = format!("SRGGB10_1X10/{W}x{H} field:none");
    let pads = [r#""lyt808 1-001a":0"#, r#""msm_csiphy1":0"#, r#""msm_csid0":0"#, r#""msm_csid0":1"#, r#""msm_vfe0_rdi0":0"#];
    let fmts: Vec<String> = pads.iter().map(|p| format!("{p}[fmt:{f}]")).collect();
    run(&[m[0], m[1], m[2], "-V", &fmts.join(",")])?;
    let sensor = ent("lyt808 1-001a")?;
    let lens = ent("ak7375 1-000c")?;
    set(&sensor, &format!("vertical_blanking={}", FLL - H as i64));

    let mut child = Command::new("v4l2-ctl")
        .args(["-d", &ent("msm_vfe0_video0")?, &format!("--set-fmt-video=width={W},height={H},pixelformat=pRAA")])
        .args(["--stream-mmap", "--stream-count=0", "--stream-to=-"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("v4l2-ctl: {e}"))?;
    let out = child.stdout.take().unwrap();
    let (tx, rx) = channel::channel();
    let (ctx, crx) = mpsc::channel();
    std::thread::spawn(move || Loop::new(sensor, lens).run(out, tx, crx));
    Ok((Camera { child, cmd: ctx }, rx))
}

struct Loop {
    sensor: String,
    lens: String,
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
    fn new(sensor: String, lens: String) -> Self {
        Loop { sensor, lens, exp: 1000, gain: 0, wb: [1.0; 3], wait: 0, af: vec![], af_best: (-1.0, 0), af_fine: false }
    }

    fn run(mut self, mut out: impl Read, tx: channel::Sender<Vec<u8>>, cmd: mpsc::Receiver<Cmd>) {
        let mut raw = vec![0u8; FSIZE];
        let mut n = 0u32;
        while out.read_exact(&mut raw).is_ok() {
            n += 1;
            if tx.send(self.preview(&raw)).is_err() {
                return;
            }
            while let Ok(c) = cmd.try_recv() {
                match c {
                    Cmd::Focus => self.start_af(),
                    Cmd::Shoot(path) => self.shoot(&raw, &path),
                }
            }
            if n == 20 {
                self.start_af(); // once exposure has settled
            }
            if self.wait > 0 {
                self.wait -= 1;
            } else if !self.af.is_empty() {
                self.step_af(&raw);
            } else {
                self.meter(&raw);
            }
        }
        eprintln!("camera: stream ended");
    }

    /// High byte of each pixel: 8 MSBs of the 10-bit value.
    fn px(raw: &[u8], x: usize, y: usize) -> f32 {
        raw[y * STRIDE + x / 4 * 5 + x % 4] as f32 * 4.0
    }

    fn meter(&mut self, raw: &[u8]) {
        let (mut s, mut cnt) = ([0f32; 3], 0f32);
        for y in (H / 8..H * 7 / 8).step_by(16) {
            for x in (W / 8..W * 7 / 8).step_by(16) {
                s[0] += Self::px(raw, x, y) - BLACK;
                s[1] += Self::px(raw, x + 1, y) - BLACK;
                s[2] += Self::px(raw, x + 1, y + 1) - BLACK;
                cnt += 1.0;
            }
        }
        let m = s.map(|v| (v / cnt).max(0.5));
        self.wb = [m[1] / m[0], 1.0, m[1] / m[2]];
        let ratio = (0.18 * WHITE / m[1]).clamp(0.5, 2.0) as f64;
        if (0.85..1.18).contains(&ratio) {
            return;
        }
        let total = self.exp as f64 * 16384.0 / (16384 - self.gain) as f64 * ratio;
        let exp = (total as i64).clamp(8, EXP_MAX);
        let again = (total / exp as f64).max(1.0);
        let gain = ((16384.0 - 16384.0 / again) as i64).min(GAIN_MAX);
        if (exp, gain) != (self.exp, self.gain) {
            (self.exp, self.gain) = (exp, gain);
            set(&self.sensor, &format!("exposure={exp},analogue_gain={gain}"));
            self.wait = SETTLE;
        }
    }

    fn start_af(&mut self) {
        self.af = (0..4096).step_by(256).collect();
        self.af.reverse();
        self.af_best = (-1.0, 0);
        self.af_fine = false;
        self.move_lens();
    }

    fn move_lens(&mut self) {
        if let Some(&p) = self.af.last() {
            set(&self.lens, &format!("focus_absolute={p}"));
            self.wait = SETTLE;
        }
    }

    fn step_af(&mut self, raw: &[u8]) {
        let pos = self.af.pop().unwrap();
        let s = sharpness(raw);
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
            set(&self.lens, &format!("focus_absolute={}", self.af_best.1));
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

    /// 2x2 bins rotated a quarter turn clockwise: the sensor is mounted sideways.
    fn preview(&self, raw: &[u8]) -> Vec<u8> {
        let l = self.lut(1.0);
        let (pw, ph) = (PW as usize, PH as usize);
        let mut px = vec![255u8; pw * ph * 4];
        for qy in 0..H / 2 {
            let r0 = &raw[2 * qy * STRIDE..][..STRIDE];
            let r1 = &raw[(2 * qy + 1) * STRIDE..][..STRIDE];
            let ox = pw - 1 - qy;
            for qx in 0..W / 2 {
                let o = qx / 2 * 5 + (qx % 2) * 2;
                let g = ((r0[o + 1] as u16 + r1[o] as u16) / 2) as usize;
                let d = (qx * pw + ox) * 4;
                px[d] = l[0][r0[o] as usize];
                px[d + 1] = l[1][g];
                px[d + 2] = l[2][r1[o + 1] as usize];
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
        let (pw, ph) = (PW as usize, PH as usize);
        let mut px = vec![255u8; pw * ph * 4];
        let ch = |v: f32, c: usize| ((((v - BLACK) * self.wb[c]) / WHITE).clamp(0.0, 1.0).powf(1.0 / 2.2) * 255.0) as u8;
        for qy in 0..H / 2 {
            let r0 = &raw[2 * qy * STRIDE..][..STRIDE];
            let r1 = &raw[(2 * qy + 1) * STRIDE..][..STRIDE];
            for qx in 0..W / 2 {
                let d = (qx * pw + pw - 1 - qy) * 4;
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

/// Laplacian energy of green in the middle of the frame.
fn sharpness(raw: &[u8]) -> f64 {
    let g = |x: usize, y: usize| Loop::px(raw, 2 * x + 1, 2 * y) as f64;
    let mut s = 0.0;
    for y in (H / 2 * 3 / 8..H / 2 * 5 / 8).step_by(2) {
        for x in (W / 2 * 3 / 8..W / 2 * 5 / 8).step_by(2) {
            let l = 4.0 * g(x, y) - g(x - 1, y) - g(x + 1, y) - g(x, y - 1) - g(x, y + 1);
            s += l * l;
        }
    }
    s
}
