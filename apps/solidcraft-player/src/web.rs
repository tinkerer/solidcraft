//! The browser host: the page's `<canvas id="player">`, a `requestAnimationFrame` loop, keyboard,
//! pointer and gamepad input, and wgpu on WebGPU where the browser has it, else WebGL2.
//!
//! Which game: `?game=URL` (a `.scgame` or a `player.json`), else `player.json` next to the
//! page, else (no such file) the built-in demo; `?demo` forces the demo. `player.json` is a
//! [`WebManifest`]: `{"bundle": "my-game.scgame"}`, or `{"game": "game.json", "baked":
//! ["baked/tank.json"]}` for an unpacked game. URLs in it are relative to it.
//!
//! The canvas carries `data-frames`, `data-steps`, `data-draws` and `data-objects` (updated
//! every frame), so a test can tell the game runs without reading pixels.
//!
//! When the scene has animation clips on the timeline, the page's `#timeline` bar shows: a play
//! button, a slider that scrubs (the game pauses while it is dragged) and the time, with the
//! latest HUD text above; the canvas then carries `data-timeline` (seconds). The player's keys
//! (P, `.`, `,`, `[`, `]`, Home, End; `Player::host_key`) work when the game does not bind them.
use std::cell::RefCell;
use std::rc::Rc;

use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;

use crate::PlayerError;
use crate::bundle::{Bundle, MAX_TOTAL, WebManifest, stem};
use crate::input::{HeldKeys, PadSnapshot, PadTracker, key_binding, mouse_binding};
use crate::player::{Player, default_providers};
use crate::renderer::{FlatRenderer, RenderTarget, Renderer, pick_format};

/// Starts the player on the page (called by `main`).
pub fn start() {
    wasm_bindgen_futures::spawn_local(async {
        if let Err(e) = run().await {
            log_error(&e.to_string());
            set_status(&format!("The game could not start: {e}"), true);
        }
    });
}

fn log_error(message: &str) {
    web_sys::console::error_1(&JsValue::from_str(message));
}

fn js_err(what: &str) -> impl Fn(JsValue) -> PlayerError + '_ {
    move |e| PlayerError::Read { path: what.to_owned(), message: e.as_string().unwrap_or_else(|| format!("{e:?}")) }
}

fn set_status(text: &str, error: bool) {
    let Some(el) = web_sys::window().and_then(|w| w.document()).and_then(|d| d.get_element_by_id("status")) else { return };
    el.set_text_content(Some(text));
    let _ = el.set_attribute(
        "class",
        if error {
            "error"
        } else if text.is_empty() {
            "hidden"
        } else {
            ""
        },
    );
}

/// `Ok(None)` for a 404 (no such file: fall back), else the body.
async fn fetch_bytes(url: &str) -> Result<Option<Vec<u8>>, PlayerError> {
    let window = web_sys::window().ok_or_else(|| PlayerError::Gpu("no window".into()))?;
    let resp = JsFuture::from(window.fetch_with_str(url)).await.map_err(js_err(url))?;
    let resp: web_sys::Response = resp.dyn_into().map_err(js_err(url))?;
    if resp.status() == 404 {
        return Ok(None);
    }
    if !resp.ok() {
        return Err(PlayerError::Read { path: url.to_owned(), message: format!("HTTP {}", resp.status()) });
    }
    let buf = JsFuture::from(resp.array_buffer().map_err(js_err(url))?).await.map_err(js_err(url))?;
    let bytes = js_sys::Uint8Array::new(&buf);
    if u64::from(bytes.length()) > MAX_TOTAL {
        return Err(PlayerError::Bundle(format!("{url} is larger than {MAX_TOTAL} bytes")));
    }
    Ok(Some(bytes.to_vec()))
}

async fn fetch_text(url: &str) -> Result<String, PlayerError> {
    let bytes = fetch_bytes(url).await?.ok_or_else(|| PlayerError::Read { path: url.to_owned(), message: "not found".into() })?;
    String::from_utf8(bytes).map_err(|_| PlayerError::Bundle(format!("{url} is not UTF-8 text")))
}

fn resolve(relative: &str, base: &str) -> Result<String, PlayerError> {
    web_sys::Url::new_with_base(relative, base).map(|u| u.href()).map_err(js_err(relative))
}

/// The game the page asks for, and the scene to start in.
async fn load_bundle() -> Result<(Bundle, Option<String>), PlayerError> {
    let window = web_sys::window().ok_or_else(|| PlayerError::Gpu("no window".into()))?;
    let page = window.location().href().map_err(js_err("the page's address"))?;
    let search = window.location().search().unwrap_or_default();
    let params = web_sys::UrlSearchParams::new_with_str(&search).map_err(js_err("the page's query"))?;
    if params.has("demo") {
        return Ok((crate::demo::demo_bundle()?, None));
    }
    let asked = params.get("game");
    let manifest_url = resolve(asked.as_deref().unwrap_or("player.json"), &page)?;
    let path = manifest_url.split(['?', '#']).next().unwrap_or("");
    if path.ends_with(".scgame") || path.ends_with(".zip") {
        set_status("Loading the game…", false);
        let bytes = fetch_bytes(&manifest_url).await?.ok_or_else(|| PlayerError::Read { path: manifest_url.clone(), message: "not found".into() })?;
        return Ok((Bundle::from_zip(&bytes, manifest_url.clone())?, None));
    }
    let Some(bytes) = fetch_bytes(&manifest_url).await? else {
        if asked.is_some() {
            return Err(PlayerError::Read { path: manifest_url, message: "not found".into() });
        }
        // No player.json beside the page: the built-in demo.
        return Ok((crate::demo::demo_bundle()?, None));
    };
    let text = String::from_utf8(bytes).map_err(|_| PlayerError::Bundle("player.json is not UTF-8 text".into()))?;
    let manifest = WebManifest::from_json(&text)?;
    set_status("Loading the game…", false);
    if let Some(bundle) = &manifest.bundle {
        let url = resolve(bundle, &manifest_url)?;
        let bytes = fetch_bytes(&url).await?.ok_or_else(|| PlayerError::Read { path: url.clone(), message: "not found".into() })?;
        return Ok((Bundle::from_zip(&bytes, url)?, manifest.scene));
    }
    let game_url = resolve(manifest.game.as_deref().unwrap_or("game.json"), &manifest_url)?;
    let game_json = fetch_text(&game_url).await?;
    let mut baked = Vec::new();
    for b in &manifest.baked {
        let url = resolve(b, &manifest_url)?;
        baked.push((format!("{}.json", stem(b)), fetch_text(&url).await?));
    }
    Ok((Bundle::from_texts(&game_json, &baked, game_url)?, manifest.scene))
}

/// The page's timeline bar.
struct TimelineBar {
    root: web_sys::Element,
    scrub: web_sys::HtmlInputElement,
    time: web_sys::Element,
    play: web_sys::Element,
    hud: web_sys::Element,
    /// The slider is being dragged, and whether the game was playing before.
    dragging: Option<bool>,
}

impl TimelineBar {
    fn find(document: &web_sys::Document) -> Option<TimelineBar> {
        let get = |id: &str| document.get_element_by_id(id);
        Some(TimelineBar {
            root: get("timeline")?,
            scrub: get("tl-scrub")?.dyn_into().ok()?,
            time: get("tl-time")?,
            play: get("tl-play")?,
            hud: get("hud")?,
            dragging: None,
        })
    }

    fn show(&self, player: &Player) {
        let Some(tl) = player.timeline() else {
            let _ = self.root.set_attribute("hidden", "");
            return;
        };
        let _ = self.root.remove_attribute("hidden");
        self.scrub.set_max(&format!("{}", tl.length.max(0.001)));
        if self.dragging.is_none() {
            self.scrub.set_value(&format!("{}", tl.time));
        }
        self.time.set_text_content(Some(&format!("{:.2} / {:.2} s", tl.time, tl.length)));
        let (label, glyph) = if player.paused { ("Play", "\u{25B6}") } else { ("Pause", "\u{275A}\u{275A}") };
        if self.play.text_content().as_deref() != Some(glyph) {
            self.play.set_text_content(Some(glyph));
            let _ = self.play.set_attribute("aria-label", label);
        }
        if self.hud.text_content().as_deref() != Some(player.hud.as_str()) {
            self.hud.set_text_content(Some(&player.hud));
        }
    }
}

struct State {
    player: Player,
    timeline: Option<TimelineBar>,
    canvas: web_sys::HtmlCanvasElement,
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    renderer: Box<dyn Renderer>,
    held: HeldKeys,
    pads: PadTracker,
    last: Option<f64>,
    frames: u64,
    steps: u64,
    failed: bool,
}

async fn run() -> Result<(), PlayerError> {
    let window = web_sys::window().ok_or_else(|| PlayerError::Gpu("no window".into()))?;
    let document = window.document().ok_or_else(|| PlayerError::Gpu("no document".into()))?;
    let canvas: web_sys::HtmlCanvasElement = document
        .get_element_by_id("player")
        .ok_or_else(|| PlayerError::Gpu("the page has no <canvas id=\"player\">".into()))?
        .dyn_into()
        .map_err(|_| PlayerError::Gpu("#player is not a canvas".into()))?;
    set_status("Loading…", false);
    let (bundle, scene) = load_bundle().await?;
    let player = Player::new(bundle, scene.as_deref(), &default_providers())?;
    if !player.bundle().game.name.is_empty() {
        document.set_title(&player.bundle().game.name);
    }

    set_status("Starting the graphics…", false);
    let desc = wgpu::InstanceDescriptor {
        backends: wgpu::Backends::BROWSER_WEBGPU | wgpu::Backends::GL,
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    };
    let instance = wgpu::util::new_instance_with_webgpu_detection(desc).await;
    let surface = instance.create_surface(wgpu::SurfaceTarget::Canvas(canvas.clone())).map_err(|e| PlayerError::Gpu(format!("the canvas: {e}")))?;
    let adapter = instance
        .request_adapter(&wgpu::RequestAdapterOptions { compatible_surface: Some(&surface), ..Default::default() })
        .await
        .map_err(|e| PlayerError::Gpu(format!("no graphics adapter: {e}")))?;
    let (device, queue) = adapter
        .request_device(&wgpu::DeviceDescriptor {
            label: Some("solidcraft-player"),
            required_limits: wgpu::Limits::downlevel_webgl2_defaults().using_resolution(adapter.limits()),
            ..Default::default()
        })
        .await
        .map_err(|e| PlayerError::Gpu(format!("no graphics device: {e}")))?;
    let (width, height) = canvas_size(&canvas, device.limits().max_texture_dimension_2d);
    canvas.set_width(width);
    canvas.set_height(height);
    let caps = surface.get_capabilities(&adapter);
    let format = pick_format(&caps.formats).ok_or_else(|| PlayerError::Gpu("the canvas offers no format".into()))?;
    let default =
        surface.get_default_config(&adapter, width, height).ok_or_else(|| PlayerError::Gpu("the adapter cannot draw to the canvas".into()))?;
    let config = wgpu::SurfaceConfiguration { format, view_formats: vec![], ..default };
    surface.configure(&device, &config);
    let info = adapter.get_info();
    let _ = canvas.set_attribute("data-backend", &format!("{:?}", info.backend));
    let renderer: Box<dyn Renderer> = Box::new(FlatRenderer::new(&device, format));
    set_status("", false);

    let state = Rc::new(RefCell::new(State {
        player,
        timeline: TimelineBar::find(&document),
        canvas: canvas.clone(),
        surface,
        device,
        queue,
        config,
        renderer,
        held: HeldKeys::default(),
        pads: PadTracker::default(),
        last: None,
        frames: 0,
        steps: 0,
        failed: false,
    }));
    listen(&window, &canvas, &state)?;
    let tick: Rc<RefCell<Option<Closure<dyn FnMut(f64)>>>> = Rc::new(RefCell::new(None));
    let next = Rc::clone(&tick);
    *tick.borrow_mut() = Some(Closure::new(move |now: f64| {
        state.borrow_mut().frame(now);
        request_frame(&next);
    }));
    request_frame(&tick);
    Ok(())
}

fn request_frame(tick: &Rc<RefCell<Option<Closure<dyn FnMut(f64)>>>>) {
    if let (Some(w), Some(c)) = (web_sys::window(), tick.borrow().as_ref()) {
        let _ = w.request_animation_frame(c.as_ref().unchecked_ref());
    }
}

/// The canvas's size on screen in device pixels, within the device's largest texture.
fn canvas_size(canvas: &web_sys::HtmlCanvasElement, max: u32) -> (u32, u32) {
    let dpr = web_sys::window().map_or(1.0, |w| w.device_pixel_ratio());
    let px = |css: i32| ((f64::from(css.max(1)) * dpr).round() as u32).clamp(1, max.max(1));
    (px(canvas.client_width()), px(canvas.client_height()))
}

fn listen(window: &web_sys::Window, canvas: &web_sys::HtmlCanvasElement, state: &Rc<RefCell<State>>) -> Result<(), PlayerError> {
    let on = |target: &web_sys::EventTarget, name: &str, f: &JsValue| {
        target.add_event_listener_with_callback(name, f.unchecked_ref()).map_err(js_err("listening for input"))
    };
    for (name, down) in [("keydown", true), ("keyup", false)] {
        let s = Rc::clone(state);
        let c = Closure::<dyn FnMut(web_sys::KeyboardEvent)>::new(move |e: web_sys::KeyboardEvent| {
            let Some(binding) = key_binding(&e.code()) else { return };
            let Ok(mut st) = s.try_borrow_mut() else { return };
            let st = &mut *st;
            let bound = st.player.bundle().game.input.actions.iter().any(|a| a.positive.iter().chain(a.negative.iter()).any(|b| b.0 == binding));
            // Keys the game uses do not scroll the page or reach the browser.
            if bound {
                e.prevent_default();
            }
            if e.repeat() {
                return;
            }
            if down && !bound {
                match st.player.host_key(&binding) {
                    Ok(true) => {
                        e.prevent_default();
                        return;
                    }
                    Ok(false) => {}
                    Err(err) => log_error(&format!("the game stopped: {err}")),
                }
            }
            if down {
                st.held.press(&mut st.player.world.input, &binding);
            } else {
                st.held.release(&mut st.player.world.input, &binding);
            }
        });
        on(window, name, c.as_ref())?;
        c.forget();
    }
    let s = Rc::clone(state);
    let blur = Closure::<dyn FnMut(web_sys::Event)>::new(move |_e: web_sys::Event| {
        if let Ok(mut st) = s.try_borrow_mut() {
            let st = &mut *st;
            st.held.release_all(&mut st.player.world.input);
        }
    });
    on(window, "blur", blur.as_ref())?;
    blur.forget();
    for (name, down) in [("pointerdown", true), ("pointerup", false)] {
        let s = Rc::clone(state);
        let c = Closure::<dyn FnMut(web_sys::PointerEvent)>::new(move |e: web_sys::PointerEvent| {
            let Some(binding) = mouse_binding(e.button()) else { return };
            e.prevent_default();
            let Ok(mut st) = s.try_borrow_mut() else { return };
            let st = &mut *st;
            if down {
                let _ = st.canvas.set_pointer_capture(e.pointer_id());
                st.held.press(&mut st.player.world.input, binding);
            } else {
                st.held.release(&mut st.player.world.input, binding);
            }
        });
        on(canvas, name, c.as_ref())?;
        c.forget();
    }
    let s = Rc::clone(state);
    let moved = Closure::<dyn FnMut(web_sys::PointerEvent)>::new(move |e: web_sys::PointerEvent| {
        let Ok(mut st) = s.try_borrow_mut() else { return };
        let (w, h) = (f64::from(st.canvas.client_width().max(1)), f64::from(st.canvas.client_height().max(1)));
        st.player.world.input.pointer = [(f64::from(e.offset_x()) / w).clamp(0.0, 1.0), (f64::from(e.offset_y()) / h).clamp(0.0, 1.0)];
    });
    on(canvas, "pointermove", moved.as_ref())?;
    moved.forget();
    listen_timeline(state)?;
    let menu = Closure::<dyn FnMut(web_sys::Event)>::new(move |e: web_sys::Event| e.prevent_default());
    on(canvas, "contextmenu", menu.as_ref())?;
    menu.forget();
    Ok(())
}

/// The timeline bar: the play button toggles pause; dragging the slider pauses the game and
/// seeks as it moves; letting go resumes it if it was playing.
fn listen_timeline(state: &Rc<RefCell<State>>) -> Result<(), PlayerError> {
    let Ok(st) = state.try_borrow() else { return Ok(()) };
    let Some(bar) = &st.timeline else { return Ok(()) };
    let (play, scrub): (web_sys::EventTarget, web_sys::EventTarget) = (bar.play.clone().into(), bar.scrub.clone().into());
    drop(st);
    let on = |target: &web_sys::EventTarget, name: &str, f: &JsValue| {
        target.add_event_listener_with_callback(name, f.unchecked_ref()).map_err(js_err("listening to the timeline"))
    };
    let s = Rc::clone(state);
    let click = Closure::<dyn FnMut(web_sys::Event)>::new(move |_e: web_sys::Event| {
        if let Ok(mut st) = s.try_borrow_mut() {
            st.player.paused = !st.player.paused;
        }
    });
    on(&play, "click", click.as_ref())?;
    click.forget();
    let s = Rc::clone(state);
    let input = Closure::<dyn FnMut(web_sys::Event)>::new(move |_e: web_sys::Event| {
        let Ok(mut st) = s.try_borrow_mut() else { return };
        let st = &mut *st;
        let Some(bar) = st.timeline.as_mut() else { return };
        if bar.dragging.is_none() {
            bar.dragging = Some(!st.player.paused);
            st.player.paused = true;
        }
        let t = bar.scrub.value().parse::<f64>().unwrap_or(0.0);
        if let Err(e) = st.player.seek(t) {
            log_error(&format!("seeking: {e}"));
        }
    });
    on(&scrub, "input", input.as_ref())?;
    input.forget();
    let s = Rc::clone(state);
    let change = Closure::<dyn FnMut(web_sys::Event)>::new(move |_e: web_sys::Event| {
        let Ok(mut st) = s.try_borrow_mut() else { return };
        let st = &mut *st;
        if let Some(was_playing) = st.timeline.as_mut().and_then(|b| b.dragging.take()) {
            st.player.paused = !was_playing;
        }
    });
    on(&scrub, "change", change.as_ref())?;
    change.forget();
    Ok(())
}

/// The first connected gamepad, in the standard layout.
fn first_pad() -> Option<PadSnapshot> {
    let pads = web_sys::window()?.navigator().get_gamepads().ok()?;
    for p in pads.iter() {
        let Ok(pad) = p.dyn_into::<web_sys::Gamepad>() else { continue };
        if !pad.connected() {
            continue;
        }
        let buttons = pad
            .buttons()
            .iter()
            .take(32)
            .map(|b| b.dyn_into::<web_sys::GamepadButton>().map_or(0.0, |b| b.value().max(f64::from(u8::from(b.pressed())))))
            .collect();
        let axes = pad.axes().iter().take(16).map(|a| a.as_f64().unwrap_or(0.0)).collect();
        return Some(PadSnapshot { buttons, axes });
    }
    None
}

impl State {
    fn frame(&mut self, now: f64) {
        let elapsed = self.last.map_or(0.0, |l| (now - l) / 1000.0);
        self.last = Some(now);
        let pad = first_pad();
        self.pads.apply(pad.as_ref(), &mut self.player.world.input);
        if !self.failed {
            match self.player.advance(elapsed) {
                Ok(n) => self.steps += u64::from(n),
                Err(e) => {
                    self.failed = true;
                    log_error(&format!("the game stopped: {e}"));
                    set_status(&format!("The game stopped: {e}"), true);
                }
            }
        }
        let (w, h) = canvas_size(&self.canvas, self.device.limits().max_texture_dimension_2d);
        if w != self.config.width || h != self.config.height {
            self.canvas.set_width(w);
            self.canvas.set_height(h);
            self.config.width = w;
            self.config.height = h;
            self.surface.configure(&self.device, &self.config);
        }
        let frame = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(f) | wgpu::CurrentSurfaceTexture::Suboptimal(f) => f,
            _ => {
                self.surface.configure(&self.device, &self.config);
                return;
            }
        };
        let view = frame.texture.create_view(&wgpu::TextureViewDescriptor::default());
        let target = RenderTarget {
            device: &self.device,
            queue: &self.queue,
            view: &view,
            format: self.config.format,
            width: self.config.width,
            height: self.config.height,
        };
        let draws = match self.renderer.render(&target, &self.player) {
            Ok(stats) => stats.draws,
            Err(e) => {
                log_error(&format!("drawing the frame: {e}"));
                0
            }
        };
        self.queue.present(frame);
        self.frames += 1;
        let c = &self.canvas;
        let _ = c.set_attribute("data-frames", &self.frames.to_string());
        let _ = c.set_attribute("data-steps", &self.steps.to_string());
        let _ = c.set_attribute("data-draws", &draws.to_string());
        let _ = c.set_attribute("data-objects", &self.player.world.scene.objects.len().to_string());
        if let Some(bar) = &self.timeline {
            bar.show(&self.player);
        }
        if let Some(tl) = self.player.timeline() {
            let _ = c.set_attribute("data-timeline", &format!("{:.3}", tl.time));
        }
    }
}
