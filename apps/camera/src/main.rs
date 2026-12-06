//! glass-camera: the camera as an ordinary Wayland app.
//!
//! One xdg toplevel at buffer scale 2: the live preview on top, the shutter
//! and the next-camera button below it. Tap the picture to refocus. The
//! stream stops while the compositor marks the window suspended (not shown).

mod camera;

use smithay_client_toolkit::{
    compositor::{CompositorHandler, CompositorState},
    delegate_dispatch2, delegate_registry,
    output::{OutputHandler, OutputState},
    reexports::{
        csd_frame::WindowState,
        calloop::{EventLoop, LoopHandle, RegistrationToken, channel::Event},
        calloop_wayland_source::WaylandSource,
    },
    registry::{ProvidesRegistryState, RegistryState},
    registry_handlers,
    seat::{Capability, SeatHandler, SeatState, touch::TouchHandler},
    shell::{
        WaylandSurface,
        xdg::{
            XdgShell,
            window::{Window, WindowConfigure, WindowDecorations, WindowHandler},
        },
    },
    shm::{Shm, ShmHandler, slot::SlotPool},
};
use smithay_client_toolkit::reexports::client::{
    Connection, QueueHandle,
    globals::registry_queue_init,
    protocol::{wl_output, wl_seat, wl_shm, wl_surface, wl_touch},
};

const SCALE: i32 = 2;
const PREVIEW_H: f64 = camera::PH as f64 / SCALE as f64; // logical
const SHUTTER_R: f64 = 36.0;
const SWITCH_R: f64 = 26.0;

struct App {
    registry: RegistryState,
    seat: SeatState,
    output: OutputState,
    shm: Shm,
    pool: SlotPool,
    window: Window,
    lh: LoopHandle<'static, App>,
    /// logical window size, set by the first configure
    size: Option<(i32, i32)>,
    suspended: bool,
    /// the controls strip under the preview, XRGB8888 at buffer scale
    controls: Vec<u8>,
    last: Option<Vec<u8>>,
    cam: Option<(camera::Camera, RegistrationToken)>,
    idx: usize,
    touch: Option<wl_touch::WlTouch>,
    exit: bool,
}

impl App {
    /// shutter and switch centres (logical), in the strip under the preview
    fn buttons(&self) -> ((f64, f64), (f64, f64)) {
        let (w, h) = self.size.unwrap_or((480, 1018));
        let y = PREVIEW_H + (h as f64 - PREVIEW_H) / 2.0;
        ((w as f64 / 2.0, y), (w as f64 - 70.0, y))
    }

    fn draw_controls(&mut self) {
        use tiny_skia::{Color, FillRule, Paint, PathBuilder, Pixmap, Stroke, Transform};
        let (w, h) = self.size.unwrap();
        let strip = (h as f64 - PREVIEW_H).max(1.0);
        let mut pm = Pixmap::new((w * SCALE) as u32, (strip * SCALE as f64) as u32).unwrap();
        pm.fill(Color::BLACK);
        let t = Transform::from_scale(SCALE as f32, SCALE as f32).pre_translate(0.0, -PREVIEW_H as f32);
        let paint = |c: Color| {
            let mut p = Paint::default();
            p.set_color(c);
            p.anti_alias = true;
            p
        };
        let circle = |x: f64, y: f64, r: f64| PathBuilder::from_circle(x as f32, y as f32, r as f32).unwrap();
        let ((sx, sy), (nx, ny)) = self.buttons();
        let white = paint(Color::WHITE);
        let stroke = Stroke { width: 4.0, ..Default::default() };
        pm.stroke_path(&circle(sx, sy, SHUTTER_R - 3.0), &white, &stroke, t, None);
        pm.fill_path(&circle(sx, sy, SHUTTER_R - 9.0), &white, FillRule::Winding, t, None);
        // next camera: two arcs chasing each other on a dark disc
        pm.fill_path(&circle(nx, ny, SWITCH_R - 1.0), &paint(Color::from_rgba8(0x3a, 0x3a, 0x3c, 255)), FillRule::Winding, t, None);
        let mut pb = PathBuilder::new();
        let (ox, oy) = ((nx - SWITCH_R) as f32, (ny - SWITCH_R) as f32);
        pb.move_to(ox + 15.0, oy + 24.0);
        pb.quad_to(ox + 18.0, oy + 12.0, ox + 35.0, oy + 18.0);
        pb.move_to(ox + 37.0, oy + 28.0);
        pb.quad_to(ox + 34.0, oy + 40.0, ox + 17.0, oy + 34.0);
        let arcs = Stroke { width: 3.0, line_cap: tiny_skia::LineCap::Round, ..Default::default() };
        pm.stroke_path(&pb.finish().unwrap(), &white, &arcs, t, None);
        let mut pb = PathBuilder::new();
        for (a, b, c) in [((37.0, 12.0), (37.0, 20.0), (29.0, 20.0)), ((15.0, 40.0), (15.0, 32.0), (23.0, 32.0))] {
            pb.move_to(ox + a.0, oy + a.1);
            pb.line_to(ox + b.0, oy + b.1);
            pb.line_to(ox + c.0, oy + c.1);
            pb.close();
        }
        pm.fill_path(&pb.finish().unwrap(), &white, FillRule::Winding, t, None);
        // RGBA (opaque, so premultiplied is plain) -> XRGB8888 bytes B, G, R, X
        let mut px = pm.take();
        px.chunks_exact_mut(4).for_each(|p| p.swap(0, 2));
        self.controls = px;
    }

    /// Show the preview frame `px` (or black) with the controls under it.
    fn present(&mut self, px: Option<&[u8]>) {
        let Some((w, h)) = self.size else { return };
        let (bw, bh) = (w * SCALE, h * SCALE);
        let stride = bw * 4;
        let (buffer, canvas) = match self.pool.create_buffer(bw, bh, stride, wl_shm::Format::Xrgb8888) {
            Ok(b) => b,
            Err(e) => return eprintln!("glass-camera: buffer: {e}"),
        };
        let ph = (camera::PH.min(bh)) as usize;
        let (pw, row) = (camera::PW.min(bw) as usize, stride as usize);
        let top = &mut canvas[..ph * row];
        match px {
            Some(px) => {
                for (y, dst) in top.chunks_exact_mut(row).enumerate() {
                    dst[..pw * 4].copy_from_slice(&px[y * camera::PW as usize * 4..][..pw * 4]);
                    dst[pw * 4..].fill(0);
                }
            }
            None => top.fill(0),
        }
        let rest = &mut canvas[ph * row..];
        let n = rest.len().min(self.controls.len());
        rest[..n].copy_from_slice(&self.controls[..n]);
        rest[n..].fill(0);

        let s = self.window.wl_surface();
        s.set_buffer_scale(SCALE);
        s.damage_buffer(0, 0, bw, bh);
        if buffer.attach_to(s).is_ok() {
            self.window.commit();
        }
    }

    fn start(&mut self) {
        if self.cam.is_some() {
            return;
        }
        match camera::start(self.idx) {
            Ok((cam, rx)) => {
                let token = self
                    .lh
                    .insert_source(rx, |ev, _, app: &mut App| {
                        if let Event::Msg(px) = ev {
                            if !app.suspended {
                                app.present(Some(&px));
                            }
                            app.last = Some(px);
                        }
                    })
                    .unwrap();
                self.cam = Some((cam, token));
            }
            Err(e) => eprintln!("glass-camera: {e}"),
        }
    }

    fn stop(&mut self) {
        if let Some((cam, token)) = self.cam.take() {
            drop(cam);
            self.lh.remove(token);
        }
    }

    fn tap(&mut self, x: f64, y: f64) {
        let ((sx, sy), (nx, ny)) = self.buttons();
        if (x - nx).hypot(y - ny) < SWITCH_R + 12.0 {
            self.idx = (self.idx + 1) % camera::SENSORS.len();
            self.stop();
            self.start();
            return;
        }
        let Some((cam, _)) = &self.cam else { return };
        let cmd = if (x - sx).hypot(y - sy) < SHUTTER_R + 12.0 {
            let dir = format!("{}/Pictures", std::env::var("HOME").unwrap_or("/tmp".into()));
            let _ = std::fs::create_dir_all(&dir);
            let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs();
            camera::Cmd::Shoot(format!("{dir}/IMG_{t}.png"))
        } else if y < PREVIEW_H {
            camera::Cmd::Focus
        } else {
            return;
        };
        let _ = cam.cmd.send(cmd);
    }
}

fn main() {
    let conn = Connection::connect_to_env().expect("no Wayland display");
    let (globals, queue) = registry_queue_init::<App>(&conn).unwrap();
    let qh: QueueHandle<App> = queue.handle();
    let mut el: EventLoop<App> = EventLoop::try_new().unwrap();
    WaylandSource::new(conn.clone(), queue).insert(el.handle()).unwrap();

    let compositor = CompositorState::bind(&globals, &qh).expect("wl_compositor");
    let xdg = XdgShell::bind(&globals, &qh).expect("xdg_wm_base");
    let shm = Shm::bind(&globals, &qh).expect("wl_shm");
    let surface = compositor.create_surface(&qh);
    let window = xdg.create_window(surface, WindowDecorations::None, &qh);
    window.set_title("Camera");
    window.set_app_id("glass-camera"); // = the .desktop file name
    window.commit();

    let pool = SlotPool::new(480 * 1056 * 4 * SCALE as usize * SCALE as usize, &shm).unwrap();
    let mut app = App {
        registry: RegistryState::new(&globals),
        seat: SeatState::new(&globals, &qh),
        output: OutputState::new(&globals, &qh),
        shm,
        pool,
        window,
        lh: el.handle(),
        size: None,
        suspended: false,
        controls: vec![],
        last: None,
        cam: None,
        idx: 0,
        touch: None,
        exit: false,
    };
    while !app.exit {
        el.dispatch(None, &mut app).unwrap();
    }
}

impl WindowHandler for App {
    fn request_close(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &Window) {
        self.exit = true;
    }

    fn configure(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &Window, cfg: WindowConfigure, _: u32) {
        let size = (cfg.new_size.0.map_or(480, |v| v.get() as i32), cfg.new_size.1.map_or(1018, |v| v.get() as i32));
        if self.size != Some(size) {
            self.size = Some(size);
            self.draw_controls();
        }
        self.suspended = cfg.state.contains(WindowState::SUSPENDED);
        if self.suspended {
            self.stop();
            self.last = None;
        } else {
            self.start();
        }
        let last = self.last.take();
        self.present(last.as_deref());
        self.last = last;
    }
}

impl TouchHandler for App {
    fn down(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_touch::WlTouch, _: u32, _: u32, _: wl_surface::WlSurface, _: i32, p: (f64, f64)) {
        self.tap(p.0, p.1);
    }
    fn up(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_touch::WlTouch, _: u32, _: u32, _: i32) {}
    fn motion(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_touch::WlTouch, _: u32, _: i32, _: (f64, f64)) {}
    fn shape(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_touch::WlTouch, _: i32, _: f64, _: f64) {}
    fn orientation(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_touch::WlTouch, _: i32, _: f64) {}
    fn cancel(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_touch::WlTouch) {}
}

impl SeatHandler for App {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seat
    }
    fn new_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
    fn new_capability(&mut self, _: &Connection, qh: &QueueHandle<Self>, seat: wl_seat::WlSeat, c: Capability) {
        if c == Capability::Touch && self.touch.is_none() {
            self.touch = self.seat.get_touch(qh, &seat).ok();
        }
    }
    fn remove_capability(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat, c: Capability) {
        if c == Capability::Touch {
            if let Some(t) = self.touch.take() {
                t.release();
            }
        }
    }
    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
}

impl CompositorHandler for App {
    fn scale_factor_changed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: i32) {}
    fn transform_changed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: wl_output::Transform) {}
    fn frame(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: u32) {}
    fn surface_enter(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: &wl_output::WlOutput) {}
    fn surface_leave(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: &wl_output::WlOutput) {}
}

impl OutputHandler for App {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.output
    }
    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
}

impl ShmHandler for App {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

impl ProvidesRegistryState for App {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry
    }
    registry_handlers![OutputState, SeatState];
}

delegate_registry!(App);
delegate_dispatch2!(App);
