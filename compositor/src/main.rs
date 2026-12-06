//! glass: a phone compositor for the OnePlus 12. One DRM output, touch, fullscreen apps,
//! and the shell drawn by the compositor itself.

use std::{path::Path, sync::Arc, time::{Duration, Instant}};

use smithay::{
    backend::{
        allocator::{
            Fourcc,
            gbm::{GbmAllocator, GbmBufferFlags, GbmDevice},
        },
        drm::{
            DrmDevice, DrmDeviceFd, DrmEvent, DrmNode, NodeType,
            compositor::FrameFlags,
            exporter::gbm::GbmFramebufferExporter,
            output::{DrmOutput, DrmOutputManager, DrmOutputRenderElements},
        },
        egl::{EGLContext, EGLDisplay, context::ContextPriority},
        input::{
            AbsolutePositionEvent, Event, InputEvent, TouchSlot, KeyboardKeyEvent, TouchEvent,
        },
        libinput::{LibinputInputBackend, LibinputSessionInterface},
        renderer::{
            ImportDma,
            element::{
                Id, Kind,
                memory::{MemoryRenderBuffer, MemoryRenderBufferRenderElement},
                solid::SolidColorRenderElement,
                surface::WaylandSurfaceRenderElement,
            },
            gles::GlesRenderer,
            utils::{CommitCounter, on_commit_buffer_handler},
        },
        session::{Event as SessionEvent, Session, libseat::LibSeatSession},
    },
    desktop::{Space, Window, WindowSurfaceType, space::SpaceRenderElements},
    input::{
        Seat, SeatHandler, SeatState,
        keyboard::FilterResult,
        touch::{DownEvent, MotionEvent, UpEvent},
    },
    output::{Mode as OutMode, Output, PhysicalProperties, Scale, Subpixel},
    reexports::{
        calloop::{
            EventLoop, Interest, LoopHandle, Mode, PostAction,
            generic::Generic,
            timer::{TimeoutAction, Timer},
        },
        drm::control::{Device as _, ModeTypeFlags, connector},
        input::Libinput,
        rustix::fs::OFlags,
        wayland_protocols::xdg::shell::server::xdg_toplevel,
        wayland_server::{
            Client, Display, DisplayHandle, Resource,
            backend::{ClientData, ClientId, DisconnectReason},
            protocol::{wl_buffer, wl_seat, wl_surface::WlSurface},
        },
    },
    render_elements,
    utils::{DeviceFd, IsAlive, Logical, Physical, Point, Rectangle, SERIAL_COUNTER, Serial, Size, Transform},
    wayland::{
        buffer::BufferHandler,
        compositor::{
            CompositorClientState, CompositorHandler, CompositorState, get_parent, is_sync_subsurface,
            with_states,
        },
        dmabuf::{DmabufGlobal, DmabufHandler, DmabufState, ImportNotifier},
        output::{OutputHandler, OutputManagerState},
        selection::{
            SelectionHandler,
            data_device::{DataDeviceHandler, DataDeviceState, WaylandDndGrabHandler, set_data_device_focus},
        },
        shell::xdg::{
            PopupSurface, PositionerState, ToplevelSurface, XdgShellHandler, XdgShellState,
            XdgToplevelSurfaceData,
        },
        shm::{ShmHandler, ShmState},
        socket::ListeningSocketSource,
    },
};

type Out = DrmOutput<GbmAllocator<DrmDeviceFd>, GbmFramebufferExporter<DrmDeviceFd>, (), DrmDeviceFd>;

render_elements! {
    pub Elem<=GlesRenderer>;
    Win=SpaceRenderElements<GlesRenderer, WaylandSurfaceRenderElement<GlesRenderer>>,
    Solid=SolidColorRenderElement,
    Mem=MemoryRenderBufferRenderElement<GlesRenderer>,
}

mod camera;
mod ui;

const SCALE: i32 = 3;
const KEY_POWER: u32 = 116;
const EDGE: f64 = 40.0; // logical px at the top that start the shade
const FLICK: f64 = 600.0; // logical px/s
/// camera screen: preview below the bar, shutter centred under it (logical)
const CAM_PREVIEW_H: f64 = ui::W * camera::PH as f64 / camera::PW as f64;
const SHUTTER: (f64, f64, f64) = (ui::W / 2.0, ui::BAR + CAM_PREVIEW_H + (ui::H - ui::BAR - CAM_PREVIEW_H) / 2.0, 36.0);
/// next-camera button, right of the shutter
const SWITCH: (f64, f64, f64) = (ui::W - 70.0, SHUTTER.1, 26.0);

struct Anim {
    from: f64,
    to: f64,
    start: Instant,
    dur: Duration,
    frames: u32,
    last: Instant,
    max_gap: Duration,
}

struct Drag {
    slot: TouchSlot,
    samples: Vec<(Instant, f64)>,
}

/// A touch the shell owns: a tap on the home screen, or the swipe up from the bottom edge.
struct Press {
    slot: TouchSlot,
    from: Point<f64, Logical>,
    to: Point<f64, Logical>,
    kind: PressKind,
}

#[derive(Clone, Copy, PartialEq)]
enum PressKind {
    Tap,
    HomeSwipe,
    Toggle(usize),
    /// brightness when the finger went down
    Bright(f64),
}

/// A texture element at a physical location; `crop` (logical, within the buffer) shows part of it.
fn tex(r: &mut GlesRenderer, loc: (f64, f64), b: &MemoryRenderBuffer, crop: Option<Rectangle<f64, Logical>>) -> Option<Elem> {
    let size = crop.map(|c| Size::from((c.size.w.round() as i32, c.size.h.round() as i32)));
    MemoryRenderBufferRenderElement::from_buffer(r, loc, b, None, crop, size, Kind::Unspecified)
        .map(Elem::Mem)
        .map_err(|e| eprintln!("texture: {e:?}"))
        .ok()
}

fn buffer((px, w, h): (Vec<u8>, i32, i32), scale: i32) -> MemoryRenderBuffer {
    MemoryRenderBuffer::from_slice(&px, Fourcc::Abgr8888, (w, h), scale, Transform::Normal, None)
}

struct State {
    dh: DisplayHandle,
    lh: LoopHandle<'static, State>,
    start: Instant,

    compositor_state: CompositorState,
    xdg_shell_state: XdgShellState,
    shm_state: ShmState,
    dmabuf_state: DmabufState,
    _dmabuf_global: DmabufGlobal,
    _output_manager_state: OutputManagerState,
    seat_state: SeatState<State>,
    data_device_state: DataDeviceState,
    seat: Seat<State>,
    space: Space<Window>,

    session: LibSeatSession,
    libinput: Libinput,
    renderer: GlesRenderer,
    _manager: DrmOutputManager<GbmAllocator<DrmDeviceFd>, GbmFramebufferExporter<DrmDeviceFd>, (), DrmDeviceFd>,
    drm_output: Out,
    output: Output,
    size: Size<i32, Logical>,

    queued: bool,
    redraw: bool,
    idle_scheduled: bool,

    bar_id: Id,
    shade_p: f64,
    anim: Option<Anim>,
    drag: Option<Drag>,
    press: Option<Press>,

    apps: Vec<ui::App>,
    windows: Vec<Window>,
    current: Option<Window>,
    home_buf: MemoryRenderBuffer,
    bar_buf: MemoryRenderBuffer,
    shade_buf: MemoryRenderBuffer,
    bar_text: (String, Option<(u32, bool)>),
    ctl_buf: MemoryRenderBuffer,
    fill_buf: MemoryRenderBuffer,
    sun_buf: MemoryRenderBuffer,
    ctl_state: ([bool; 4], Option<(u32, bool)>),
    bright: f64,
    shot: bool,

    cam: Option<(camera::Camera, smithay::reexports::calloop::RegistrationToken)>,
    cam_buf: MemoryRenderBuffer,
    shutter_buf: MemoryRenderBuffer,
    switch_buf: MemoryRenderBuffer,
    cam_idx: usize,
    cam_bg: Id,
}

impl State {
    fn schedule(&mut self) {
        self.redraw = true;
        if self.queued || self.idle_scheduled {
            return;
        }
        self.idle_scheduled = true;
        self.lh.insert_idle(|s| {
            s.idle_scheduled = false;
            s.render();
        });
    }

    fn render(&mut self) {
        if self.queued || !self.session.is_active() {
            return;
        }
        self.redraw = false;
        self.step_anim();
        self.space.refresh();
        self.windows.retain(|w| w.alive());
        if self.current.as_ref().is_some_and(|w| !w.alive()) {
            self.current = None;
        }

        // Front to back: shade, status bar, then the open app or the home screen.
        let mut elems: Vec<Elem> = Vec::new();
        let r = &mut self.renderer;
        if self.shade_p > 0.0 {
            let y = -((1.0 - self.shade_p) * (self.size.h * SCALE) as f64).round();
            let s = SCALE as f64;
            let (px, py, pw, ph) = ui::PILL;
            let sun = ui::SUN;
            elems.extend(tex(r, ((px + (pw - sun) / 2.0) * s, y + (py + ph - sun - 18.0) * s), &self.sun_buf, None));
            let fill = (self.bright * ph).round();
            if fill > 0.0 {
                let crop = Rectangle::new((0.0, ph - fill).into(), (pw, fill).into());
                elems.extend(tex(r, (px * s, y + (py + ph - fill) * s), &self.fill_buf, Some(crop)));
            }
            elems.extend(tex(r, (0.0, y), &self.ctl_buf, None));
            elems.extend(tex(r, (0.0, y), &self.shade_buf, None));
        }
        elems.extend(tex(r, (0.0, 0.0), &self.bar_buf, None));
        if self.cam.is_some() {
            let s = SCALE as f64;
            let (cx, cy, r) = SHUTTER;
            elems.extend(tex(&mut self.renderer, ((cx - r) * s, (cy - r) * s), &self.shutter_buf, None));
            let (cx, cy, r) = SWITCH;
            elems.extend(tex(&mut self.renderer, ((cx - r) * s, (cy - r) * s), &self.switch_buf, None));
            let size = Size::from((ui::W as i32, CAM_PREVIEW_H.round() as i32));
            match MemoryRenderBufferRenderElement::from_buffer(&mut self.renderer, (0.0, ui::BAR * s), &self.cam_buf, None, None, Some(size), Kind::Unspecified) {
                Ok(e) => elems.push(Elem::Mem(e)),
                Err(e) => eprintln!("camera texture: {e:?}"),
            }
            let all = Rectangle::<i32, Physical>::from_size((self.size.w * SCALE, self.size.h * SCALE).into());
            elems.push(Elem::Solid(SolidColorRenderElement::new(self.cam_bg.clone(), all, CommitCounter::default(), [0.0, 0.0, 0.0, 1.0], Kind::Unspecified)));
        } else if self.current.is_some() {
            let bar = Rectangle::<i32, Physical>::from_size((self.size.w * SCALE, ui::BAR as i32 * SCALE).into());
            elems.push(Elem::Solid(SolidColorRenderElement::new(
                self.bar_id.clone(),
                bar,
                CommitCounter::default(),
                [0.0, 0.0, 0.0, 1.0],
                Kind::Unspecified,
            )));
            match self.space.render_elements_for_output(&mut self.renderer, &self.output, 1.0) {
                Ok(w) => elems.extend(w.into_iter().map(Elem::Win)),
                Err(e) => eprintln!("space: {e:?}"),
            }
        } else {
            elems.extend(tex(r, (0.0, 0.0), &self.home_buf, None));
        }

        if std::mem::take(&mut self.shot) {
            if let Err(e) = self.screenshot(&elems) {
                eprintln!("screenshot: {e}");
            }
        }

        match self.drm_output.render_frame(&mut self.renderer, &elems, [0.05, 0.06, 0.10, 1.0], FrameFlags::DEFAULT) {
            Ok(res) if !res.is_empty => match self.drm_output.queue_frame(()) {
                Ok(()) => self.queued = true,
                Err(e) => eprintln!("queue: {e:?}"),
            },
            Ok(_) => {
                // Nothing changed: still answer frame callbacks, at display rate.
                self.lh
                    .insert_source(Timer::from_duration(Duration::from_millis(8)), |_, _, s| {
                        s.send_frames();
                        if s.anim.is_some() {
                            s.render(); // an animation step can round to no visible change
                        }
                        TimeoutAction::Drop
                    })
                    .unwrap();
            }
            Err(e) => eprintln!("render: {e:?}"),
        }
    }

    fn on_vblank(&mut self) {
        let _ = self.drm_output.frame_submitted();
        self.queued = false;
        if let Some(a) = &mut self.anim {
            let now = Instant::now();
            a.frames += 1;
            a.max_gap = a.max_gap.max(now - a.last);
            a.last = now;
        }
        self.send_frames();
        if self.redraw || self.anim.is_some() {
            self.render();
        }
    }

    fn send_frames(&self) {
        let t = self.start.elapsed();
        let out = self.output.clone();
        for w in self.space.elements() {
            w.send_frame(&self.output, t, Some(Duration::ZERO), |_, _| Some(out.clone()));
        }
    }

    fn step_anim(&mut self) {
        let Some(a) = &self.anim else { return };
        let t = (a.start.elapsed().as_secs_f64() / a.dur.as_secs_f64()).min(1.0);
        let e = 1.0 - (1.0 - t).powi(3);
        self.shade_p = a.from + (a.to - a.from) * e;
        if t >= 1.0 {
            let secs = a.start.elapsed().as_secs_f64();
            eprintln!(
                "anim: {} frames in {:.0} ms = {:.0} fps, max gap {:.1} ms",
                a.frames,
                secs * 1000.0,
                a.frames as f64 / secs,
                a.max_gap.as_secs_f64() * 1000.0
            );
            self.anim = None;
        }
    }

    fn animate_to(&mut self, to: f64) {
        let dist = (to - self.shade_p).abs();
        let now = Instant::now();
        self.anim = Some(Anim {
            from: self.shade_p,
            to,
            start: now,
            dur: Duration::from_secs_f64((0.3 * dist).max(0.12)),
            frames: 0,
            last: now,
            max_gap: Duration::ZERO,
        });
        self.schedule();
    }

    fn open_camera(&mut self) {
        if self.cam.is_some() {
            return;
        }
        match camera::start(self.cam_idx) {
            Ok((cam, rx)) => {
                let token = self
                    .lh
                    .insert_source(rx, |ev, _, s| {
                        if let smithay::reexports::calloop::channel::Event::Msg(px) = ev {
                            let mut ctx = s.cam_buf.render();
                            let _ = ctx.draw(|b| {
                                b.copy_from_slice(&px);
                                Ok::<_, ()>(vec![Rectangle::from_size((camera::PW, camera::PH).into())])
                            });
                            drop(ctx);
                            s.schedule();
                        }
                    })
                    .unwrap();
                self.show(None);
                self.cam = Some((cam, token));
                self.schedule();
            }
            Err(e) => eprintln!("camera: {e}"),
        }
    }

    fn close_camera(&mut self) {
        if let Some((cam, token)) = self.cam.take() {
            drop(cam);
            self.lh.remove(token);
        }
    }

    fn camera_tap(&mut self, x: f64, y: f64) {
        let Some((cam, _)) = &self.cam else { return };
        let (sx, sy, sr) = SWITCH;
        if (x - sx).hypot(y - sy) < sr + 12.0 {
            self.cam_idx = (self.cam_idx + 1) % camera::SENSORS.len();
            self.close_camera();
            self.open_camera();
            return;
        }
        let (cx, cy, r) = SHUTTER;
        let cmd = if (x - cx).hypot(y - cy) < r + 12.0 {
            let dir = format!("{}/Pictures", std::env::var("HOME").unwrap_or("/tmp".into()));
            let _ = std::fs::create_dir_all(&dir);
            let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs();
            camera::Cmd::Shoot(format!("{dir}/IMG_{t}.png"))
        } else {
            camera::Cmd::Focus
        };
        let _ = cam.cmd.send(cmd);
    }

    fn show(&mut self, w: Option<Window>) {
        self.close_camera();
        if let Some(old) = self.current.take() {
            self.space.unmap_elem(&old);
        }
        let focus = w.as_ref().and_then(|w| w.toplevel()).map(|t| t.wl_surface().clone());
        if let Some(w) = &w {
            self.space.map_element(w.clone(), (0, ui::BAR as i32), true);
        }
        self.current = w;
        let kb = self.seat.get_keyboard().unwrap();
        kb.set_focus(self, focus, SERIAL_COUNTER.next_serial());
        self.schedule();
    }

    fn open_app(&mut self, i: usize) {
        eprintln!("open {}", self.apps[i].id);
        if self.apps[i].id == ui::CAMERA {
            return self.open_camera();
        }
        let id = self.apps[i].id.to_lowercase();
        let running = self.windows.iter().find(|w| {
            let tl = w.toplevel().unwrap();
            with_states(tl.wl_surface(), |s| {
                s.data_map.get::<XdgToplevelSurfaceData>().unwrap().lock().unwrap().app_id.clone()
            })
            .is_some_and(|a| a.to_lowercase() == id)
        });
        match running.cloned() {
            Some(w) => self.show(Some(w)),
            None => ui::launch(&self.apps[i]),
        }
    }

    fn tick_controls(&mut self) {
        let now = (
            [!ui::rfkill_blocked("wlan"), !ui::rfkill_blocked("bluetooth"), ui::rfkill_blocked("all"), false],
            ui::battery(),
        );
        if now != self.ctl_state {
            self.ctl_state = now;
            self.draw_controls();
        }
    }

    fn draw_controls(&mut self) {
        let (on, batt) = self.ctl_state;
        self.ctl_buf = buffer(ui::rasterize(&ui::controls_svg(on, batt), ui::W, ui::CC_H, SCALE as f32), SCALE);
        self.schedule();
    }

    fn toggle(&mut self, i: usize) {
        let on = &mut self.ctl_state.0;
        match i {
            0 => ui::rfkill(on[0], "wlan"),
            1 => ui::rfkill(on[1], "bluetooth"),
            2 => {
                ui::rfkill(!on[2], "all");
                on[0] = on[2];
                on[1] = on[2];
            }
            _ => {
                self.animate_to(0.0);
                if let Some(a) = self.apps.iter().position(|a| a.id == "glass-settings") {
                    self.open_app(a);
                }
                return;
            }
        }
        on[i] = !on[i];
        self.draw_controls();
    }

    /// Render the frame offscreen and save it as $XDG_RUNTIME_DIR/glass-shot.png.
    fn screenshot(&mut self, elems: &[Elem]) -> Result<(), String> {
        use smithay::backend::renderer::{Bind, ExportMem, Offscreen, damage::OutputDamageTracker, gles::GlesTexture};
        let (w, h) = (self.size.w * SCALE, self.size.h * SCALE);
        let r = &mut self.renderer;
        let mut tex: GlesTexture = r.create_buffer(Fourcc::Abgr8888, (w, h).into()).map_err(|e| e.to_string())?;
        let mut fb = r.bind(&mut tex).map_err(|e| e.to_string())?;
        let mut dt = OutputDamageTracker::new((w, h), SCALE as f64, Transform::Normal);
        dt.render_output(r, &mut fb, 0, elems, [0.05, 0.06, 0.10, 1.0]).map_err(|e| format!("{e:?}"))?;
        let map = r.copy_framebuffer(&fb, Rectangle::from_size((w, h).into()), Fourcc::Abgr8888).map_err(|e| e.to_string())?;
        let px = r.map_texture(&map).map_err(|e| e.to_string())?.to_vec();
        let dir = std::env::var("XDG_RUNTIME_DIR").unwrap_or("/tmp".into());
        ui::dump(&dir, "glass-shot", &(px, w, h));
        eprintln!("screenshot saved");
        Ok(())
    }

    /// Debug commands from $XDG_RUNTIME_DIR/glass-cmd: "shot", "tap X Y" (logical), "home".
    fn run_cmd(&mut self) {
        let path = format!("{}/glass-cmd", std::env::var("XDG_RUNTIME_DIR").unwrap_or("/tmp".into()));
        let Ok(text) = std::fs::read_to_string(&path) else { return };
        let _ = std::fs::remove_file(&path);
        for line in text.lines() {
            let w: Vec<&str> = line.split_whitespace().collect();
            match w.as_slice() {
                ["shot"] => {
                    self.shot = true;
                    self.schedule();
                }
                ["home"] => self.show(None),
                ["tap", x, y] => {
                    let (x, y) = (x.parse().unwrap_or(0.0), y.parse().unwrap_or(0.0));
                    self.tap_at(x, y);
                }
                _ => eprintln!("glass-cmd: {line}?"),
            }
        }
    }

    fn tap_at(&mut self, x: f64, y: f64) {
        if self.shade_p == 1.0 {
            if let Some(ui::Ctl::Toggle(i)) = ui::ctl_hit(x, y) {
                self.toggle(i);
            }
        } else if self.cam.is_some() {
            self.camera_tap(x, y);
        } else if self.current.is_none() {
            if let Some(ui::Hit::App(i)) = ui::hit(&self.apps, x, y) {
                self.open_app(i);
            }
        }
    }

    fn tick_bar(&mut self) {
        self.run_cmd();
        self.tick_controls();
        let now = (ui::clock(), ui::battery());
        if now != self.bar_text {
            self.bar_buf = buffer(ui::rasterize(&ui::bar_svg(&now.0, now.1), ui::W, ui::BAR, SCALE as f32), SCALE);
            self.bar_text = now;
            self.schedule();
        }
    }

    fn surface_under(&self, pos: Point<f64, Logical>) -> Option<(WlSurface, Point<f64, Logical>)> {
        let (w, loc) = self.space.element_under(pos)?;
        w.surface_under(pos - loc.to_f64(), WindowSurfaceType::ALL)
            .map(|(s, p)| (s, (p + loc).to_f64()))
    }

    fn on_input(&mut self, ev: InputEvent<LibinputInputBackend>) {
        let size = self.size;
        match ev {
            InputEvent::Keyboard { event } => {
                let code = event.key_code();
                if code.raw() == KEY_POWER + 8 {
                    return; // logind owns the power key
                }
                let kb = self.seat.get_keyboard().unwrap();
                kb.input::<(), _>(self, code, event.state(), SERIAL_COUNTER.next_serial(), Event::<LibinputInputBackend>::time(&event), |_, _, _| {
                    FilterResult::Forward
                });
            }
            InputEvent::TouchDown { event } => {
                let pos = event.position_transformed(size);
                let slot = TouchEvent::slot(&event);
                if self.shade_p == 1.0 && self.anim.is_none() && self.drag.is_none() && self.press.is_none() {
                    let kind = match ui::ctl_hit(pos.x, pos.y) {
                        Some(ui::Ctl::Toggle(i)) => Some(PressKind::Toggle(i)),
                        Some(ui::Ctl::Bright) => Some(PressKind::Bright(self.bright)),
                        None => None,
                    };
                    if let Some(kind) = kind {
                        self.press = Some(Press { slot, from: pos, to: pos, kind });
                        return;
                    }
                }
                if self.drag.is_none() && (pos.y < EDGE || self.shade_p > 0.0) {
                    if self.shade_p == 0.0 {
                        self.bright = ui::brightness();
                    }
                    self.anim = None;
                    self.drag = Some(Drag { slot, samples: vec![(Instant::now(), pos.y)] });
                    return;
                }
                let home_swipe = (self.current.is_some() || self.cam.is_some()) && pos.y > size.h as f64 - 24.0;
                if self.press.is_none() && (home_swipe || self.current.is_none()) {
                    let kind = if home_swipe { PressKind::HomeSwipe } else { PressKind::Tap };
                    self.press = Some(Press { slot, from: pos, to: pos, kind });
                    return;
                }
                let focus = self.surface_under(pos);
                if let Some((s, _)) = &focus {
                    let kb = self.seat.get_keyboard().unwrap();
                    kb.set_focus(self, Some(s.clone()), SERIAL_COUNTER.next_serial());
                }
                let touch = self.seat.get_touch().unwrap();
                touch.down(self, focus, &DownEvent {
                    slot: TouchEvent::slot(&event),
                    location: pos,
                    serial: SERIAL_COUNTER.next_serial(),
                    time: Event::<LibinputInputBackend>::time(&event),
                });
            }
            InputEvent::TouchMotion { event } => {
                let pos = event.position_transformed(size);
                let slot = TouchEvent::slot(&event);
                if let Some(d) = &mut self.drag {
                    if d.slot == slot {
                        let (_, y0) = d.samples[0];
                        d.samples.push((Instant::now(), pos.y));
                        if d.samples.len() > 6 {
                            d.samples.remove(1);
                        }
                        // Opening from the edge follows the finger; closing drags from where it is.
                        let base = if self.shade_p > 0.0 && y0 >= EDGE { 1.0 } else { 0.0 };
                        let p = (base + (pos.y - y0) / size.h as f64).clamp(0.0, 1.0);
                        if p != self.shade_p {
                            self.shade_p = p;
                            self.schedule();
                        }
                        return;
                    }
                }
                if let Some(p) = self.press.as_mut().filter(|p| p.slot == slot) {
                    p.to = pos;
                    if let PressKind::Bright(v0) = p.kind {
                        // relative, like iOS: the pill does not jump to the finger
                        let v = (v0 - (pos.y - p.from.y) / ui::PILL.3).clamp(0.01, 1.0);
                        if v != self.bright {
                            self.bright = v;
                            ui::set_brightness(v);
                            self.schedule();
                        }
                    }
                    return;
                }
                let focus = self.surface_under(pos);
                let touch = self.seat.get_touch().unwrap();
                touch.motion(self, focus, &MotionEvent { slot: TouchEvent::slot(&event), location: pos, time: Event::<LibinputInputBackend>::time(&event) });
            }
            InputEvent::TouchUp { event } => {
                let slot = TouchEvent::slot(&event);
                if self.drag.as_ref().is_some_and(|d| d.slot == slot) {
                    let d = self.drag.take().unwrap();
                    let v = match (d.samples.first(), d.samples.last()) {
                        (Some(a), Some(b)) if b.0 > a.0 => (b.1 - a.1) / (b.0 - a.0).as_secs_f64(),
                        _ => 0.0,
                    };
                    let open = v > FLICK || (v > -FLICK && self.shade_p > 0.35);
                    self.animate_to(if open { 1.0 } else { 0.0 });
                    return;
                }
                if self.press.as_ref().is_some_and(|p| p.slot == slot) {
                    let p = self.press.take().unwrap();
                    let (dx, dy) = (p.to.x - p.from.x, p.to.y - p.from.y);
                    let tap = dx.hypot(dy) < 12.0;
                    match p.kind {
                        PressKind::HomeSwipe if dy < -60.0 => self.show(None),
                        PressKind::Tap | PressKind::Toggle(_) if tap => self.tap_at(p.from.x, p.from.y),
                        _ => {}
                    }
                    return;
                }
                let touch = self.seat.get_touch().unwrap();
                touch.up(self, &UpEvent { slot: TouchEvent::slot(&event), serial: SERIAL_COUNTER.next_serial(), time: Event::<LibinputInputBackend>::time(&event) });
            }
            InputEvent::TouchFrame { .. } => {
                let touch = self.seat.get_touch().unwrap();
                touch.frame(self);
            }
            InputEvent::TouchCancel { .. } => {
                let touch = self.seat.get_touch().unwrap();
                touch.cancel(self);
            }
            _ => {}
        }
    }
}

// ---- protocol handlers ----

#[derive(Default)]
struct ClientState {
    compositor_state: CompositorClientState,
}
impl ClientData for ClientState {
    fn initialized(&self, _: ClientId) {}
    fn disconnected(&self, _: ClientId, _: DisconnectReason) {}
}

impl CompositorHandler for State {
    fn compositor_state(&mut self) -> &mut CompositorState {
        &mut self.compositor_state
    }
    fn client_compositor_state<'a>(&self, client: &'a Client) -> &'a CompositorClientState {
        &client.get_data::<ClientState>().unwrap().compositor_state
    }
    fn commit(&mut self, surface: &WlSurface) {
        on_commit_buffer_handler::<Self>(surface);
        if !is_sync_subsurface(surface) {
            let mut root = surface.clone();
            while let Some(p) = get_parent(&root) {
                root = p;
            }
            if let Some(w) = self.space.elements().find(|w| w.toplevel().unwrap().wl_surface() == &root) {
                w.on_commit();
            }
        }
        if let Some(w) = self.space.elements().find(|w| w.toplevel().unwrap().wl_surface() == surface) {
            let sent = with_states(surface, |s| {
                s.data_map.get::<XdgToplevelSurfaceData>().unwrap().lock().unwrap().initial_configure_sent
            });
            if !sent {
                w.toplevel().unwrap().send_configure();
            }
        }
        self.schedule();
    }
}

impl BufferHandler for State {
    fn buffer_destroyed(&mut self, _: &wl_buffer::WlBuffer) {}
}

impl ShmHandler for State {
    fn shm_state(&self) -> &ShmState {
        &self.shm_state
    }
}

impl DmabufHandler for State {
    fn dmabuf_state(&mut self) -> &mut DmabufState {
        &mut self.dmabuf_state
    }
    fn dmabuf_imported(&mut self, _: &DmabufGlobal, dmabuf: smithay::backend::allocator::dmabuf::Dmabuf, notifier: ImportNotifier) {
        if self.renderer.import_dmabuf(&dmabuf, None).is_ok() {
            let _ = notifier.successful::<State>();
        } else {
            notifier.failed();
        }
    }
}

impl XdgShellHandler for State {
    fn xdg_shell_state(&mut self) -> &mut XdgShellState {
        &mut self.xdg_shell_state
    }
    fn new_toplevel(&mut self, surface: ToplevelSurface) {
        surface.with_pending_state(|s| {
            s.size = Some((self.size.w, self.size.h - ui::BAR as i32).into());
            s.states.set(xdg_toplevel::State::Activated);
            s.states.set(xdg_toplevel::State::Maximized);
        });
        eprintln!("new window");
        let w = Window::new_wayland_window(surface);
        self.windows.push(w.clone());
        self.show(Some(w));
    }
    fn new_popup(&mut self, _: PopupSurface, _: PositionerState) {}
    fn grab(&mut self, _: PopupSurface, _: wl_seat::WlSeat, _: Serial) {}
    fn reposition_request(&mut self, surface: PopupSurface, positioner: PositionerState, token: u32) {
        surface.with_pending_state(|s| {
            s.geometry = positioner.get_geometry();
            s.positioner = positioner;
        });
        surface.send_repositioned(token);
    }
}

impl SeatHandler for State {
    type KeyboardFocus = WlSurface;
    type PointerFocus = WlSurface;
    type TouchFocus = WlSurface;
    fn seat_state(&mut self) -> &mut SeatState<State> {
        &mut self.seat_state
    }
    fn focus_changed(&mut self, seat: &Seat<Self>, focused: Option<&WlSurface>) {
        let client = focused.and_then(|s| self.dh.get_client(s.id()).ok());
        set_data_device_focus(&self.dh, seat, client);
    }
}

impl SelectionHandler for State {
    type SelectionUserData = ();
}
impl DataDeviceHandler for State {
    fn data_device_state(&mut self) -> &mut DataDeviceState {
        &mut self.data_device_state
    }
}
impl smithay::input::dnd::DndGrabHandler for State {}
impl WaylandDndGrabHandler for State {}
impl OutputHandler for State {}
impl smithay::wayland::pointer_constraints::PointerConstraintsHandler for State {}

smithay::delegate_dispatch2!(State);

// ---- startup ----

fn main() {
    let mut event_loop: EventLoop<'static, State> = EventLoop::try_new().unwrap();
    let display: Display<State> = Display::new().unwrap();
    let dh = display.handle();

    let (mut session, session_notifier) = LibSeatSession::new().expect("libseat session");

    let card = std::env::var("GLASS_CARD").unwrap_or("/dev/dri/card1".into());
    let fd = session
        .open(Path::new(&card), OFlags::RDWR | OFlags::CLOEXEC | OFlags::NOCTTY | OFlags::NONBLOCK)
        .expect("open drm card");
    let fd = DrmDeviceFd::new(DeviceFd::from(fd));
    let (drm, drm_notifier) = DrmDevice::new(fd.clone(), true).expect("drm device");
    let gbm = GbmDevice::new(fd.clone()).expect("gbm");
    let egl = unsafe { EGLDisplay::new(gbm.clone()).expect("egl display") };
    let ctx = EGLContext::new_with_priority(&egl, ContextPriority::High).expect("egl context");
    let mut renderer = unsafe { GlesRenderer::new(ctx).expect("gles") };
    let render_node = DrmNode::from_file(&fd)
        .ok()
        .and_then(|n| n.node_with_type(NodeType::Render).and_then(Result::ok));

    // The one connected connector, its preferred mode, and a crtc it can use.
    let res = drm.resource_handles().unwrap();
    let conn = res
        .connectors()
        .iter()
        .filter_map(|c| drm.get_connector(*c, false).ok())
        .find(|c| c.state() == connector::State::Connected)
        .expect("no connected connector");
    let mode = *conn
        .modes()
        .iter()
        .find(|m| m.mode_type().contains(ModeTypeFlags::PREFERRED))
        .unwrap_or(&conn.modes()[0]);
    let crtc = conn
        .encoders()
        .iter()
        .filter_map(|e| drm.get_encoder(*e).ok())
        .flat_map(|e| res.filter_crtcs(e.possible_crtcs()))
        .next()
        .expect("no crtc");
    let (w, h) = mode.size();
    eprintln!("mode {}x{}@{} on {:?}", w, h, mode.vrefresh(), conn.interface());

    let output = Output::new(
        "DSI-1".into(),
        PhysicalProperties {
            size: conn.size().map(|(a, b)| (a as i32, b as i32)).unwrap_or((0, 0)).into(),
            subpixel: Subpixel::Unknown,
            make: "OnePlus".into(),
            model: "12".into(),
            serial_number: String::new(),
        },
    );
    let out_mode = OutMode::from(mode);
    output.change_current_state(Some(out_mode), Some(Transform::Normal), Some(Scale::Integer(SCALE)), Some((0, 0).into()));
    output.set_preferred(out_mode);
    output.create_global::<State>(&dh);

    let allocator = GbmAllocator::new(gbm.clone(), GbmBufferFlags::RENDERING | GbmBufferFlags::SCANOUT);
    let exporter = GbmFramebufferExporter::new(gbm.clone(), render_node.into());
    let render_formats = renderer.egl_context().dmabuf_render_formats().clone();
    let mut manager = DrmOutputManager::new(
        drm,
        allocator,
        exporter,
        Some(gbm.clone()),
        [Fourcc::Argb8888, Fourcc::Abgr8888, Fourcc::Xrgb8888],
        render_formats,
    );
    let drm_output: Out = manager
        .lock()
        .initialize_output::<_, Elem>(crtc, mode, &[conn.handle()], &output, None, &mut renderer, &DrmOutputRenderElements::default())
        .expect("init output");

    let mut libinput = Libinput::new_with_udev::<LibinputSessionInterface<LibSeatSession>>(session.clone().into());
    libinput.udev_assign_seat(&session.seat()).unwrap();

    let mut dmabuf_state = DmabufState::new();
    let dmabuf_global = dmabuf_state.create_global::<State>(&dh, renderer.dmabuf_formats());

    let mut seat_state = SeatState::new();
    let mut seat = seat_state.new_wl_seat(&dh, "seat0");
    seat.add_keyboard(Default::default(), 300, 30).unwrap();
    seat.add_touch();

    let mut space = Space::default();
    space.map_output(&output, (0, 0));
    let size: Size<i32, Logical> = (w as i32 / SCALE, h as i32 / SCALE).into();

    let lh = event_loop.handle();
    let socket = ListeningSocketSource::new_auto().unwrap();
    let socket_name = socket.socket_name().to_os_string();
    lh.insert_source(socket, |stream, _, s| {
        s.dh.insert_client(stream, Arc::new(ClientState::default())).unwrap();
    })
    .unwrap();
    lh.insert_source(Generic::new(display, Interest::READ, Mode::Level), |_, d, s| {
        unsafe { d.get_mut().dispatch_clients(s).unwrap() };
        Ok(PostAction::Continue)
    })
    .unwrap();
    lh.insert_source(drm_notifier, |ev, _, s| match ev {
        DrmEvent::VBlank(_) => s.on_vblank(),
        DrmEvent::Error(e) => eprintln!("drm: {e:?}"),
    })
    .unwrap();
    lh.insert_source(LibinputInputBackend::new(libinput.clone()), |ev, _, s| s.on_input(ev)).unwrap();
    lh.insert_source(session_notifier, |ev, _, s| match ev {
        SessionEvent::PauseSession => {
            s.libinput.suspend();
            s._manager.pause();
        }
        SessionEvent::ActivateSession => {
            let _ = s.libinput.resume();
            let _ = s._manager.lock().activate(false);
            s.queued = false;
            s.drm_output.reset_buffers();
            s.schedule();
        }
    })
    .unwrap();

    let t0 = Instant::now();
    let apps = ui::apps();
    if let Ok(dir) = std::env::var("GLASS_DUMP") {
        ui::dump(&dir, "home", &ui::rasterize(&ui::home_svg(&apps), ui::W, ui::H, 1.0));
        ui::dump(&dir, "shade", &ui::rasterize(&ui::shade_svg(), ui::W, ui::H, 1.0));
        let on = [true, false, false, false];
        let body = format!("{}{}", ui::shade_svg(), ui::controls_svg(on, ui::battery()));
        ui::dump(&dir, "control", &ui::rasterize(&body, ui::W, ui::H, 1.0));
        ui::dump(&dir, "bar", &ui::rasterize(&ui::bar_svg(&ui::clock(), ui::battery()), ui::W, ui::BAR, 1.0));
    }
    let mut state = State {
        dh: dh.clone(),
        lh: lh.clone(),
        start: Instant::now(),
        compositor_state: CompositorState::new::<State>(&dh),
        xdg_shell_state: XdgShellState::new::<State>(&dh),
        shm_state: ShmState::new::<State>(&dh, vec![]),
        dmabuf_state,
        _dmabuf_global: dmabuf_global,
        _output_manager_state: OutputManagerState::new_with_xdg_output::<State>(&dh),
        seat_state,
        data_device_state: DataDeviceState::new::<State>(&dh),
        seat,
        space,
        session,
        libinput,
        renderer,
        _manager: manager,
        drm_output,
        output,
        size,
        queued: false,
        redraw: false,
        idle_scheduled: false,
        bar_id: Id::new(),
        shade_p: 0.0,
        anim: None,
        drag: None,
        press: None,
        home_buf: buffer(ui::rasterize(&ui::home_svg(&apps), ui::W, ui::H, SCALE as f32), SCALE),
        shade_buf: buffer(ui::rasterize(&ui::shade_svg(), ui::W, ui::H, 1.0), 1),
        bar_buf: buffer(ui::rasterize("", ui::W, ui::BAR, 1.0), 1),
        bar_text: Default::default(),
        ctl_buf: buffer(ui::rasterize("", ui::W, ui::CC_H, 1.0), 1),
        fill_buf: buffer(ui::rasterize(&ui::pill_fill_svg(), ui::PILL.2, ui::PILL.3, SCALE as f32), SCALE),
        sun_buf: buffer(ui::rasterize(&ui::sun_svg(), ui::SUN, ui::SUN, SCALE as f32), SCALE),
        ctl_state: ([false; 4], None),
        bright: ui::brightness(),
        shot: false,
        cam: None,
        cam_buf: MemoryRenderBuffer::new(Fourcc::Abgr8888, (camera::PW, camera::PH), 1, Transform::Normal, None),
        shutter_buf: buffer(ui::rasterize(&ui::shutter_svg(), SHUTTER.2 * 2.0, SHUTTER.2 * 2.0, SCALE as f32), SCALE),
        switch_buf: buffer(ui::rasterize(&ui::switch_svg(), SWITCH.2 * 2.0, SWITCH.2 * 2.0, SCALE as f32), SCALE),
        cam_idx: 0,
        cam_bg: Id::new(),
        apps,
        windows: Vec::new(),
        current: None,
    };
    eprintln!("shell drawn in {:?}", t0.elapsed());
    state.tick_bar();
    lh.insert_source(Timer::from_duration(Duration::from_secs(1)), |_, _, s| {
        s.tick_bar();
        TimeoutAction::ToDuration(Duration::from_secs(1))
    })
    .unwrap();

    // SAFETY: single-threaded, before any child is spawned.
    unsafe { std::env::set_var("WAYLAND_DISPLAY", &socket_name) };
    eprintln!("WAYLAND_DISPLAY={}", socket_name.to_string_lossy());
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some((cmd, rest)) = args.split_first() {
        let _ = std::process::Command::new(cmd).args(rest).current_dir(std::env::var("HOME").unwrap_or("/".into())).spawn();
    }

    // GLASS_DEMO=1: open and close the shade every second, to measure frame pacing.
    if std::env::var_os("GLASS_DEMO").is_some() {
        lh.insert_source(Timer::from_duration(Duration::from_secs(1)), |_, _, s| {
            s.animate_to(if s.shade_p > 0.5 { 0.0 } else { 1.0 });
            TimeoutAction::ToDuration(Duration::from_secs(1))
        })
        .unwrap();
    }

    state.schedule();
    event_loop.run(None, &mut state, |s| {
        let _ = s.dh.flush_clients();
    })
    .unwrap();
}
