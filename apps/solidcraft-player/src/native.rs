//! The native host: a winit window with a wgpu surface, redrawn continuously. Each redraw feeds
//! real time to [`Player::advance`] (fixed steps) and draws the scene through a [`Renderer`].
//!
//! Keys: the game's bindings; Escape quits (unless the game binds `key:Escape`), F3 toggles
//! the frame statistics in the title, P pauses (unless bound), `.` single-steps while paused, and
//! the timeline keys seek (`,` `[` `]` Home End; see `Player::host_key`).
use std::io::Write;
use std::sync::Arc;

use std::time::Instant;
use winit::application::ApplicationHandler;
use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::PhysicalKey;
use winit::window::{Window, WindowId};

use crate::PlayerError;
use crate::input::{HeldKeys, key_binding};
use crate::player::Player;
use crate::renderer::{RenderTarget, Renderer, RendererChoice, pick_format};

struct Gpu {
    window: Arc<Window>,
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    renderer: Box<dyn Renderer>,
}

struct App {
    player: Player,
    gpu: Option<Gpu>,
    held: HeldKeys,
    last: Option<Instant>,
    error: Option<PlayerError>,
    show_stats: bool,
    fps: (u32, Instant, f64),
    title: String,
    choice: RendererChoice,
    /// The HUD revision last shown.
    hud_seen: u64,
    shown_title: String,
}

/// Opens a window and plays until it is closed.
pub fn run(player: Player, choice: RendererChoice) -> Result<(), PlayerError> {
    let event_loop = EventLoop::new().map_err(|e| PlayerError::Gpu(format!("no window system: {e}")))?;
    event_loop.set_control_flow(ControlFlow::Poll);
    let title = if player.bundle().game.name.is_empty() { "SolidCraft Player".to_owned() } else { player.bundle().game.name.clone() };
    let mut app = App {
        player,
        gpu: None,
        held: HeldKeys::default(),
        last: None,
        error: None,
        show_stats: false,
        fps: (0, Instant::now(), 0.0),
        title,
        choice,
        hud_seen: 0,
        shown_title: String::new(),
    };
    event_loop.run_app(&mut app).map_err(|e| PlayerError::Gpu(e.to_string()))?;
    match app.error {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

impl App {
    fn open(&mut self, event_loop: &ActiveEventLoop) -> Result<Gpu, PlayerError> {
        let attrs = Window::default_attributes().with_title(self.title.clone()).with_inner_size(winit::dpi::LogicalSize::new(1280.0, 720.0));
        let window = Arc::new(event_loop.create_window(attrs).map_err(|e| PlayerError::Gpu(format!("opening the window: {e}")))?);
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
        let surface = instance.create_surface(Arc::clone(&window)).map_err(|e| PlayerError::Gpu(format!("the window's surface: {e}")))?;
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: Some(&surface),
            ..Default::default()
        }))
        .map_err(|e| PlayerError::Gpu(format!("no graphics adapter: {e}")))?;
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("solidcraft-player"),
            required_limits: wgpu::Limits::downlevel_webgl2_defaults().using_resolution(adapter.limits()),
            ..Default::default()
        }))
        .map_err(|e| PlayerError::Gpu(format!("no graphics device: {e}")))?;
        let caps = surface.get_capabilities(&adapter);
        let format = pick_format(&caps.formats).ok_or_else(|| PlayerError::Gpu("the surface offers no format".into()))?;
        let size = window.inner_size();
        let (width, height) = (size.width.max(1), size.height.max(1));
        let default =
            surface.get_default_config(&adapter, width, height).ok_or_else(|| PlayerError::Gpu("the adapter cannot draw to this window".into()))?;
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            present_mode: wgpu::PresentMode::AutoVsync,
            view_formats: vec![],
            ..default
        };
        surface.configure(&device, &config);
        let info = adapter.get_info();
        log::info!("drawing with {} on {:?}", info.name, info.backend);
        let renderer: Box<dyn Renderer> = self.choice.make(&device, &queue, format, self.player.bundle());
        Ok(Gpu { window, surface, device, queue, config, renderer })
    }

    fn game_binds(&self, binding: &str) -> bool {
        self.player.bundle().game.input.actions.iter().any(|a| a.positive.iter().chain(a.negative.iter()).any(|b| b.0 == binding))
    }

    fn redraw(&mut self) {
        let now = Instant::now();
        let elapsed = self.last.map_or(0.0, |l| now.duration_since(l).as_secs_f64());
        self.last = Some(now);
        if let Err(e) = self.player.advance(elapsed) {
            log::error!("the game stopped: {e}");
            self.error = Some(e);
            self.player.paused = true;
        }
        let Some(gpu) = &mut self.gpu else { return };
        // The HUD: every change on stdout, the main text and the clock in the title.
        if self.player.hud.revision != self.hud_seen {
            self.hud_seen = self.player.hud.revision;
            let text = self.player.hud.text();
            if !text.is_empty() {
                let _ = writeln!(std::io::stdout(), "── {}\n{text}", self.title);
            }
        }
        if !self.show_stats {
            let mut title = self.title.clone();
            for part in [self.player.hud.text().lines().next().unwrap_or_default().to_owned(), self.player.clock_status()] {
                if !part.is_empty() {
                    title = format!("{title} · {part}");
                }
            }
            if title != self.shown_title {
                gpu.window.set_title(&title);
                self.shown_title = title;
            }
        }
        let frame = match gpu.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(f) | wgpu::CurrentSurfaceTexture::Suboptimal(f) => f,
            _ => {
                // Lost, outdated or timed out: configure again and try next frame.
                gpu.surface.configure(&gpu.device, &gpu.config);
                return;
            }
        };
        let view = frame.texture.create_view(&wgpu::TextureViewDescriptor::default());
        let target = RenderTarget {
            device: &gpu.device,
            queue: &gpu.queue,
            view: &view,
            format: gpu.config.format,
            width: gpu.config.width,
            height: gpu.config.height,
        };
        match gpu.renderer.render(&target, &self.player) {
            Ok(stats) => {
                self.fps.0 += 1;
                let since = now.duration_since(self.fps.1).as_secs_f64();
                if since >= 0.5 {
                    self.fps = (0, now, f64::from(self.fps.0) / since);
                    if self.show_stats {
                        let timeline = self.player.timeline().map_or_else(String::new, |tl| format!(" · {:.2} / {:.2} s", tl.time, tl.length));
                        gpu.window.set_title(&format!(
                            "{} · {:.0} fps · {} draws · {} triangles · {} objects{}{timeline}",
                            self.title,
                            self.fps.2,
                            stats.draws,
                            stats.triangles,
                            self.player.world.scene.objects.len(),
                            if self.player.paused { " · paused" } else { "" }
                        ));
                    }
                }
            }
            Err(e) => log::warn!("drawing the frame: {e}"),
        }
        gpu.queue.present(frame);
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.gpu.is_some() {
            return;
        }
        match self.open(event_loop) {
            Ok(gpu) => {
                gpu.window.request_redraw();
                self.gpu = Some(gpu);
            }
            Err(e) => {
                log::error!("{e}");
                self.error = Some(e);
                event_loop.exit();
            }
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(size) => {
                if let Some(gpu) = &mut self.gpu {
                    gpu.config.width = size.width.max(1);
                    gpu.config.height = size.height.max(1);
                    gpu.surface.configure(&gpu.device, &gpu.config);
                }
                self.player.world.input.viewport = [f64::from(size.width.max(1)), f64::from(size.height.max(1))];
            }
            WindowEvent::MouseWheel { delta, .. } => {
                // A wheel notch is a press and release (one step sees it).
                let dy = match delta {
                    MouseScrollDelta::LineDelta(_, y) => f64::from(y),
                    MouseScrollDelta::PixelDelta(p) => p.y,
                };
                if dy.is_finite() && dy != 0.0 {
                    let binding = if dy > 0.0 { "mouse:wheel_up" } else { "mouse:wheel_down" };
                    self.player.world.input.press(binding);
                    self.player.world.input.release(binding);
                }
            }
            WindowEvent::Focused(false) => self.held.release_all(&mut self.player.world.input),
            WindowEvent::KeyboardInput { event, .. } => {
                let PhysicalKey::Code(code) = event.physical_key else { return };
                let Some(binding) = key_binding(&format!("{code:?}")) else { return };
                let down = event.state == ElementState::Pressed;
                if down && !event.repeat && !self.game_binds(&binding) {
                    match binding.as_str() {
                        "key:Escape" => return event_loop.exit(),
                        "key:F3" => self.show_stats = !self.show_stats,
                        other => {
                            if let Err(e) = self.player.host_key(other) {
                                log::error!("the game stopped: {e}");
                            }
                        }
                    }
                }
                if event.repeat {
                    return;
                }
                if down {
                    self.held.press(&mut self.player.world.input, &binding);
                } else {
                    self.held.release(&mut self.player.world.input, &binding);
                }
            }
            WindowEvent::MouseInput { state, button, .. } => {
                let name = match button {
                    MouseButton::Left => "mouse:left",
                    MouseButton::Right => "mouse:right",
                    MouseButton::Middle => "mouse:middle",
                    MouseButton::Back => "mouse:back",
                    MouseButton::Forward => "mouse:forward",
                    MouseButton::Other(_) => return,
                };
                if state == ElementState::Pressed {
                    self.held.press(&mut self.player.world.input, name);
                } else {
                    self.held.release(&mut self.player.world.input, name);
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                if let Some(gpu) = &self.gpu {
                    let (w, h) = (f64::from(gpu.config.width.max(1)), f64::from(gpu.config.height.max(1)));
                    self.player.world.input.viewport = [w, h];
                    crate::input::set_pointer(&mut self.player.world.input, position.x / w, position.y / h);
                }
            }
            WindowEvent::RedrawRequested => {
                self.redraw();
                if let Some(gpu) = &self.gpu {
                    gpu.window.request_redraw();
                }
            }
            _ => {}
        }
    }
}
