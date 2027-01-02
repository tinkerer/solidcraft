//! The browser host: the page's `<canvas id="player">`, a `requestAnimationFrame` loop, keyboard,
//! pointer and gamepad input, and wgpu on WebGPU where the browser has it, else WebGL2.
//!
//! Which game: `?game=URL` (a `.scgame` or a `player.json`), else `player.json` next to the
//! page, else (no such file) the built-in demo; `?demo` forces the demo. `player.json` is a
//! [`WebManifest`]: `{"bundle": "my-game.scgame"}`, or `{"game": "game.json", "baked":
//! ["baked/tank.json"]}` for an unpacked game. URLs in it are relative to it.
//!
//! Which mode: `?mode=<scene>` (or a mode's title or number); switching modes in the overlay
//! puts the new one there with `history.replaceState`, without reloading. `?view=<bookmark or
//! front|side|top|iso>` starts at a view, `?t=<seconds>` seeks the timeline, `?paused` starts
//! paused, `?ui=0` hides the overlay. Every value is checked and a bad one is ignored.
//!
//! The overlay (toolbar, info panel, transport, hotspots) is HTML over the canvas, built from
//! [`crate::ui::UiModel`] by [`crate::ui_html`]; its buttons come back as
//! [`crate::ui::UiAction`]s.
//!
//! The canvas carries `data-frames`, `data-steps`, `data-draws`, `data-objects`, `data-mode`,
//! `data-time`, `data-camera` and `data-selected` (updated every frame), so a test can tell the
//! game runs without reading pixels.
use std::cell::RefCell;
use std::rc::Rc;

use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;

use crate::PlayerError;
use crate::bundle::{Bundle, MAX_TOTAL, WebManifest, stem};
use crate::camera::Preset;
use crate::host::{Host, PointerKind};
use crate::input::{HeldKeys, PadSnapshot, PadTracker, key_binding, mouse_binding};
use crate::player::default_providers;
use crate::renderer::{RenderTarget, Renderer, RendererChoice, pick_format};
use crate::ui::{UiAction, UiModel, text};
use crate::ui_html;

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
    let mut bundle = Bundle::from_texts(&game_json, &baked, game_url)?;
    for f in manifest.files.iter().take(crate::bundle::MAX_FILES) {
        // Kept under the same relative path; anything leaving the folder is refused.
        let key = f.trim_start_matches("./");
        if key.starts_with('/') || key.split('/').any(|p| p == "..") || key.contains(':') {
            return Err(PlayerError::Bundle(format!("player.json: {f:?} is not a path in the game")));
        }
        let url = resolve(f, &manifest_url)?;
        let bytes = fetch_bytes(&url).await?.ok_or_else(|| PlayerError::Read { path: url.clone(), message: "not found".into() })?;
        bundle.files.insert(key.to_owned(), bytes);
    }
    Ok((bundle, manifest.scene))
}

struct State {
    host: Host,
    canvas: web_sys::HtmlCanvasElement,
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    renderer: Box<dyn Renderer>,
    /// The overlay the HUD text goes in.
    hud: Option<web_sys::HtmlElement>,
    hud_seen: u64,
    overlay: Option<Overlay>,
    held: HeldKeys,
    pads: PadTracker,
    last: Option<f64>,
    frames: u64,
    steps: u64,
    failed: bool,
}

/// The page's query: `?mode=`, `?view=`, `?t=`, `?ui=0` (see docs/game-engine/wiki/player.md).
struct PageParams {
    mode: Option<String>,
    view: Option<String>,
    time: Option<f64>,
    paused: bool,
    ui: bool,
}

fn page_params(window: &web_sys::Window) -> PageParams {
    let search = window.location().search().unwrap_or_default();
    let p = web_sys::UrlSearchParams::new_with_str(&search).ok();
    let get = |k: &str| p.as_ref().and_then(|p| p.get(k)).filter(|v| !v.is_empty() && v.len() <= 256);
    PageParams {
        mode: get("mode"),
        view: get("view"),
        time: get("t").and_then(|t| t.parse::<f64>().ok()).filter(|t| t.is_finite() && *t >= 0.0),
        paused: p.as_ref().is_some_and(|p| p.has("paused")),
        ui: get("ui").is_none_or(|v| v != "0"),
    }
}

async fn run() -> Result<(), PlayerError> {
    let window = web_sys::window().ok_or_else(|| PlayerError::Gpu("no window".into()))?;
    let document = window.document().ok_or_else(|| PlayerError::Gpu("no document".into()))?;
    let canvas = find_canvas(&document)?;
    let _ = canvas.set_attribute("tabindex", "0");
    let hud = hud_element(&document);
    set_status("Loading…", false);
    let (bundle, scene) = load_bundle().await?;
    let params = page_params(&window);
    let mut host = Host::new(bundle, params.mode.as_deref(), scene.as_deref(), default_providers())?;
    if !host.bundle().game.name.is_empty() {
        document.set_title(&host.bundle().game.name);
    }
    if let Some(v) = &params.view {
        if let Some(p) = Preset::parse(v) {
            host.preset(p);
        } else {
            host.bookmark(v);
        }
    }
    if params.paused {
        host.player.paused = true;
    }
    if let Some(t) = params.time {
        host.seek(t, params.paused)?;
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
    let search = window.location().search().unwrap_or_default();
    let choice = web_sys::UrlSearchParams::new_with_str(&search)
        .ok()
        .and_then(|p| p.get("renderer"))
        .and_then(|r| RendererChoice::parse(&r))
        .unwrap_or_default();
    let renderer: Box<dyn Renderer> = choice.make(&device, &queue, format, host.bundle());
    set_status("", false);
    let overlay = if params.ui { Overlay::new(&document) } else { None };

    let state = Rc::new(RefCell::new(State {
        host,
        canvas: canvas.clone(),
        surface,
        device,
        queue,
        config,
        renderer,
        hud,
        hud_seen: u64::MAX,
        overlay,
        held: HeldKeys::default(),
        pads: PadTracker::default(),
        last: None,
        frames: 0,
        steps: 0,
        failed: false,
    }));
    listen(&window, &canvas, &state)?;
    let root = state.borrow().overlay.as_ref().map(|o| o.root.clone());
    if let Some(root) = root {
        listen_overlay(&window, &root, &canvas, &state)?;
    }
    let tick: Rc<RefCell<Option<Closure<dyn FnMut(f64)>>>> = Rc::new(RefCell::new(None));
    let next = Rc::clone(&tick);
    *tick.borrow_mut() = Some(Closure::new(move |now: f64| {
        state.borrow_mut().frame(now);
        request_frame(&next);
    }));
    request_frame(&tick);
    Ok(())
}

/// The page's player canvas: `#player`, `#solidcraft-player` (the build step's page), or a new
/// one filling the page.
fn find_canvas(document: &web_sys::Document) -> Result<web_sys::HtmlCanvasElement, PlayerError> {
    for id in ["player", "solidcraft-player"] {
        if let Some(el) = document.get_element_by_id(id) {
            return el.dyn_into().map_err(|_| PlayerError::Gpu(format!("#{id} is not a canvas")));
        }
    }
    let body = document.body().ok_or_else(|| PlayerError::Gpu("the page has no body".into()))?;
    let canvas: web_sys::HtmlCanvasElement =
        document.create_element("canvas").map_err(js_err("making the canvas"))?.dyn_into().map_err(|_| PlayerError::Gpu("not a canvas".into()))?;
    canvas.set_id("player");
    let _ = canvas.style().set_css_text("display:block;width:100vw;height:100vh;touch-action:none;outline:none");
    body.append_child(&canvas).map_err(js_err("adding the canvas"))?;
    Ok(canvas)
}

/// The HUD overlay: the page's `#hud`, or a new one over the canvas's top-left corner.
fn hud_element(document: &web_sys::Document) -> Option<web_sys::HtmlElement> {
    if let Some(el) = document.get_element_by_id("hud") {
        return el.dyn_into().ok();
    }
    let el: web_sys::HtmlElement = document.create_element("div").ok()?.dyn_into().ok()?;
    el.set_id("hud");
    let _ = el.style().set_css_text(
        "position:fixed;left:12px;top:10px;display:none;white-space:pre;pointer-events:none;\
         font:600 16px/1.35 ui-monospace,SFMono-Regular,Menlo,monospace;color:#f2f4f8;text-shadow:0 1px 2px #000,0 0 6px #000",
    );
    document.body()?.append_child(&el).ok()?;
    Some(el)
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

fn game_binds(host: &Host, binding: &str) -> bool {
    host.bundle().game.input.actions.iter().any(|a| a.positive.iter().chain(a.negative.iter()).any(|b| b.0 == binding))
}

fn pointer_kind(e: &web_sys::PointerEvent) -> PointerKind {
    match e.pointer_type().as_str() {
        "touch" => PointerKind::Touch,
        "pen" => PointerKind::Pen,
        _ => PointerKind::Mouse,
    }
}

fn listen(window: &web_sys::Window, canvas: &web_sys::HtmlCanvasElement, state: &Rc<RefCell<State>>) -> Result<(), PlayerError> {
    let on = |target: &web_sys::EventTarget, name: &str, f: &JsValue| {
        target.add_event_listener_with_callback(name, f.unchecked_ref()).map_err(js_err("listening for input"))
    };
    for (name, down) in [("keydown", true), ("keyup", false)] {
        let s = Rc::clone(state);
        let c = Closure::<dyn FnMut(web_sys::KeyboardEvent)>::new(move |e: web_sys::KeyboardEvent| {
            // Typing in a field of the overlay is not play.
            if e.target().and_then(|t| t.dyn_into::<web_sys::HtmlInputElement>().ok()).is_some_and(|i| i.type_() == "text") {
                return;
            }
            if e.ctrl_key() || e.meta_key() || e.alt_key() {
                return;
            }
            let Some(binding) = key_binding(&e.code()) else { return };
            let Ok(mut st) = s.try_borrow_mut() else { return };
            let st = &mut *st;
            let bound = game_binds(&st.host, &binding);
            // Keys the game uses do not scroll the page or reach the browser.
            if bound {
                e.prevent_default();
            }
            if e.repeat() {
                return;
            }
            match st.host.key(&binding, down, bound) {
                Ok(true) => e.prevent_default(),
                Ok(false) => {}
                Err(err) => log_error(&format!("the game stopped: {err}")),
            }
            if down {
                st.held.press(&mut st.host.player.world.input, &binding);
            } else {
                st.held.release(&mut st.host.player.world.input, &binding);
            }
        });
        on(window, name, c.as_ref())?;
        c.forget();
    }
    let s = Rc::clone(state);
    let blur = Closure::<dyn FnMut(web_sys::Event)>::new(move |_e: web_sys::Event| {
        if let Ok(mut st) = s.try_borrow_mut() {
            let st = &mut *st;
            st.held.release_all(&mut st.host.player.world.input);
            st.host.pointer_cancel();
        }
    });
    on(window, "blur", blur.as_ref())?;
    blur.forget();
    for (name, down) in [("pointerdown", true), ("pointerup", false), ("pointercancel", false)] {
        let s = Rc::clone(state);
        let cancel = name == "pointercancel";
        let c = Closure::<dyn FnMut(web_sys::PointerEvent)>::new(move |e: web_sys::PointerEvent| {
            e.prevent_default();
            let Ok(mut st) = s.try_borrow_mut() else { return };
            let st = &mut *st;
            let at = [f64::from(e.offset_x()), f64::from(e.offset_y())];
            let binding = mouse_binding(e.button());
            let bound = binding.is_some_and(|b| game_binds(&st.host, b));
            if down {
                let _ = st.canvas.set_pointer_capture(e.pointer_id());
                let _ = st.canvas.focus();
                if let Some(b) = binding {
                    st.held.press(&mut st.host.player.world.input, b);
                }
                st.host.pointer_down(e.pointer_id(), pointer_kind(&e), e.button(), at, e.shift_key(), bound);
            } else {
                if let Some(b) = binding {
                    st.held.release(&mut st.host.player.world.input, b);
                }
                if cancel {
                    st.host.pointer_cancel();
                } else {
                    st.host.pointer_up(e.pointer_id(), at);
                }
            }
        });
        on(canvas, name, c.as_ref())?;
        c.forget();
    }
    let s = Rc::clone(state);
    let moved = Closure::<dyn FnMut(web_sys::PointerEvent)>::new(move |e: web_sys::PointerEvent| {
        let Ok(mut st) = s.try_borrow_mut() else { return };
        let st = &mut *st;
        let (w, h) = (f64::from(st.canvas.client_width().max(1)), f64::from(st.canvas.client_height().max(1)));
        let (x, y) = (f64::from(e.offset_x()), f64::from(e.offset_y()));
        st.host.player.world.input.pointer = [(x / w).clamp(0.0, 1.0), (y / h).clamp(0.0, 1.0)];
        st.host.pointer_move(e.pointer_id(), [x, y]);
    });
    on(canvas, "pointermove", moved.as_ref())?;
    moved.forget();
    let s = Rc::clone(state);
    let wheel = Closure::<dyn FnMut(web_sys::WheelEvent)>::new(move |e: web_sys::WheelEvent| {
        e.prevent_default();
        let Ok(mut st) = s.try_borrow_mut() else { return };
        // Lines and pages as pixels.
        let scale = match e.delta_mode() {
            1 => 16.0,
            2 => 400.0,
            _ => 1.0,
        };
        st.host.wheel(e.delta_y() * scale);
    });
    let opts = web_sys::AddEventListenerOptions::new();
    opts.set_passive(false);
    canvas
        .add_event_listener_with_callback_and_add_event_listener_options("wheel", wheel.as_ref().unchecked_ref(), &opts)
        .map_err(js_err("listening for the wheel"))?;
    wheel.forget();
    let menu = Closure::<dyn FnMut(web_sys::Event)>::new(move |e: web_sys::Event| e.prevent_default());
    on(canvas, "contextmenu", menu.as_ref())?;
    menu.forget();
    Ok(())
}

/// The `data-act` (or `data-jog`) of the overlay element an event came from, and its value.
fn acted(e: &web_sys::Event, attr: &str) -> Option<(web_sys::Element, String)> {
    let el: web_sys::Element = e.target()?.dyn_into().ok()?;
    let el = el.closest(&format!("[{attr}]")).ok()??;
    let act = el.get_attribute(attr)?;
    Some((el, act))
}

fn listen_overlay(
    window: &web_sys::Window,
    root: &web_sys::HtmlElement,
    canvas: &web_sys::HtmlCanvasElement,
    state: &Rc<RefCell<State>>,
) -> Result<(), PlayerError> {
    let on = |target: &web_sys::EventTarget, name: &str, f: &JsValue| {
        target.add_event_listener_with_callback(name, f.unchecked_ref()).map_err(js_err("listening to the overlay"))
    };
    let run = |s: &Rc<RefCell<State>>, a: Option<UiAction>| {
        let Some(a) = a else { return };
        let Ok(mut st) = s.try_borrow_mut() else { return };
        if let Err(err) = st.host.action(a) {
            log_error(&format!("the player: {err}"));
        }
    };
    // Buttons.
    let s = Rc::clone(state);
    let cv = canvas.clone();
    let click = Closure::<dyn FnMut(web_sys::Event)>::new(move |e: web_sys::Event| {
        let Some((el, act)) = acted(&e, "data-act") else { return };
        if el.tag_name().eq_ignore_ascii_case("input") {
            return;
        }
        let value = el.get_attribute("data-value");
        run(&s, UiAction::parse(&act, value.as_deref()));
        // Keys go back to the game (Space on a focused button would press it again).
        let _ = cv.focus();
    });
    on(root, "click", click.as_ref())?;
    click.forget();
    // Sliders (controls and the scrub bar).
    let s = Rc::clone(state);
    let input = Closure::<dyn FnMut(web_sys::Event)>::new(move |e: web_sys::Event| {
        let Some((el, act)) = acted(&e, "data-act") else { return };
        let Ok(i) = el.dyn_into::<web_sys::HtmlInputElement>() else { return };
        run(&s, UiAction::parse(&act, Some(&i.value())));
    });
    on(root, "input", input.as_ref())?;
    input.forget();
    // Holding a jog button, and grabbing the scrub bar.
    let s = Rc::clone(state);
    let down = Closure::<dyn FnMut(web_sys::Event)>::new(move |e: web_sys::Event| {
        if let Some((_, act)) = acted(&e, "data-jog") {
            e.prevent_default();
            run(&s, UiAction::parse(&act, None));
        } else if let Some((el, act)) = acted(&e, "data-act")
            && act == "seek"
            && el.id() == "sc-scrub"
        {
            if let Ok(mut st) = s.try_borrow_mut()
                && let Some(o) = st.overlay.as_mut()
            {
                o.scrubbing = true;
            }
            run(&s, Some(UiAction::ScrubStart));
        }
    });
    on(root, "pointerdown", down.as_ref())?;
    down.forget();
    // Letting go anywhere stops jogs and ends a scrub.
    for name in ["pointerup", "pointercancel"] {
        let s = Rc::clone(state);
        let up = Closure::<dyn FnMut(web_sys::Event)>::new(move |_e: web_sys::Event| {
            let scrubbing = s.try_borrow_mut().ok().and_then(|mut st| st.overlay.as_mut().map(|o| std::mem::take(&mut o.scrubbing))).unwrap_or(false);
            run(&s, Some(UiAction::JogStop));
            if scrubbing {
                run(&s, Some(UiAction::ScrubEnd));
            }
        });
        on(window, name, up.as_ref())?;
        up.forget();
    }
    Ok(())
}

/// The overlay in the page: the root element and what it shows now.
struct Overlay {
    root: web_sys::HtmlElement,
    document: web_sys::Document,
    structure: String,
    spots: String,
    scrubbing: bool,
    idle: bool,
    collapsed: bool,
}

impl Overlay {
    fn new(document: &web_sys::Document) -> Option<Overlay> {
        let style = document.create_element("style").ok()?;
        style.set_text_content(Some(ui_html::CSS));
        document.head()?.append_child(&style).ok()?;
        let root: web_sys::HtmlElement = document.create_element("div").ok()?.dyn_into().ok()?;
        root.set_id("sc-ui");
        document.body()?.append_child(&root).ok()?;
        Some(Overlay {
            root,
            document: document.clone(),
            structure: String::new(),
            spots: String::new(),
            scrubbing: false,
            idle: false,
            collapsed: false,
        })
    }

    fn el(&self, id: &str) -> Option<web_sys::HtmlElement> {
        self.document.get_element_by_id(id).and_then(|e| e.dyn_into().ok())
    }

    fn show(&mut self, m: &UiModel, viewport: [f64; 2]) {
        let key = format!("{}#{}#{:?}#{}", m.structure_key(), m.camera.source, m.camera.game_camera, m.camera.following);
        if key != self.structure {
            self.root.set_inner_html(&ui_html::overlay_html(m));
            self.structure = key;
            self.spots.clear();
        }
        if self.idle != m.idle || self.collapsed != m.collapsed {
            self.idle = m.idle;
            self.collapsed = m.collapsed;
            let class = [m.idle.then_some("idle"), m.collapsed.then_some("collapsed")].into_iter().flatten().collect::<Vec<_>>().join(" ");
            let _ = self.root.set_attribute("class", &class);
        }
        let t = &m.transport;
        if let Some(b) = self.el("sc-play") {
            b.set_inner_text(if t.paused { "▶" } else { "⏸" });
            b.set_title(if t.paused { text::PLAY } else { text::PAUSE });
        }
        if let Some(e) = self.el("sc-time") {
            let s = match t.duration {
                Some(d) => format!("{} / {}", ui_html::clock(t.time), ui_html::clock(d)),
                None => ui_html::clock(t.time),
            };
            e.set_inner_text(&s);
        }
        if let Some(e) = self.el("sc-speed") {
            e.set_inner_text(&format!("{:.2}×", t.speed));
        }
        if let Some(e) = self.el("sc-loop") {
            let _ = e.set_attribute("class", if t.looping { "on" } else { "" });
        }
        if !self.scrubbing
            && let Some(i) = self.el("sc-scrub").and_then(|e| e.dyn_into::<web_sys::HtmlInputElement>().ok())
        {
            i.set_value(&format!("{}", t.time));
        }
        if let Some(e) = self.el("sc-progress") {
            let w = t.seeking.map_or(0.0, |p| p * 100.0);
            let _ = e.style().set_property("width", &format!("{w:.1}%"));
            e.set_title(if t.seeking.is_some() { text::SEEKING } else { "" });
        }
        if let Some(e) = self.el("sc-caption") {
            let c = t.caption.clone().unwrap_or_default();
            e.set_inner_text(&c);
            let _ = e.style().set_property("display", if c.is_empty() { "none" } else { "block" });
        }
        if let Some(e) = self.el("sc-hover") {
            let h = m.hover.clone().unwrap_or_default();
            e.set_inner_text(&h);
            let _ = e.style().set_property("display", if h.is_empty() { "none" } else { "block" });
        }
        if let Some(i) = &m.info {
            for c in &i.controls {
                let key = format!("{}:{}", i.object, c.id);
                let text = ui_html::value_text(c);
                if let Ok(list) = self.document.query_selector_all(&format!("[data-valtext=\"{}\"]", css_escape(&key))) {
                    for n in 0..list.length() {
                        if let Some(e) = list.item(n).and_then(|n| n.dyn_into::<web_sys::HtmlElement>().ok()) {
                            e.set_inner_text(&text);
                        }
                    }
                }
                if let Ok(Some(e)) = self.document.query_selector(&format!("[data-val=\"{}\"]", css_escape(&key))) {
                    if let Ok(input) = e.clone().dyn_into::<web_sys::HtmlInputElement>() {
                        let active = self.document.active_element().is_some_and(|a| a == e);
                        if !active {
                            input.set_value(&format!("{}", c.value));
                        }
                    } else if let Ok(b) = e.dyn_into::<web_sys::HtmlElement>() {
                        let _ = b.set_attribute("data-value", if c.value >= 0.5 { "0" } else { "1" });
                        let _ = b.set_attribute("class", if c.value >= 0.5 { "use on" } else { "use" });
                        b.set_inner_text(&text);
                    }
                }
                if let Ok(list) = self.document.query_selector_all(&format!("[data-choice=\"{}\"]", css_escape(&key))) {
                    for n in 0..list.length() {
                        if let Some(e) = list.item(n).and_then(|n| n.dyn_into::<web_sys::Element>().ok()) {
                            let mine = e.get_attribute("data-value").and_then(|v| v.parse::<f64>().ok()).is_some_and(|v| (v - c.value).abs() < 0.5);
                            let _ = e.set_attribute("class", if mine { "choice on" } else { "choice" });
                        }
                    }
                }
            }
        }
        // Hotspots: rebuilt when the set changes, moved every frame.
        if let Some(box_) = self.el("sc-spots") {
            let key = ui_html::hotspots_key(&m.hotspots);
            if key != self.spots {
                box_.set_inner_html(&ui_html::hotspots_html(&m.hotspots));
                self.spots = key;
            } else {
                let kids = box_.children();
                for (n, s) in m.hotspots.iter().enumerate() {
                    if let Some(e) = kids.item(n as u32).and_then(|e| e.dyn_into::<web_sys::HtmlElement>().ok()) {
                        let _ = e.style().set_property("left", &format!("{:.3}%", s.x * 100.0));
                        let _ = e.style().set_property("top", &format!("{:.3}%", s.y * 100.0));
                    }
                }
            }
        }
        let _ = viewport;
    }
}

/// `s` safe inside a double-quoted CSS attribute selector.
fn css_escape(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).flat_map(|c| if c == '"' || c == '\\' { vec!['\\', c] } else { vec![c] }).collect()
}

/// Puts `?mode=<scene>` in the address without reloading (other parameters kept).
fn update_address(scene: &str) {
    let Some(window) = web_sys::window() else { return };
    let Ok(href) = window.location().href() else { return };
    let Ok(url) = web_sys::Url::new(&href) else { return };
    url.search_params().set("mode", scene);
    url.search_params().delete("t");
    if let Ok(history) = window.history() {
        let _ = history.replace_state_with_url(&JsValue::NULL, "", Some(&url.href()));
    }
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
        self.pads.apply(pad.as_ref(), &mut self.host.player.world.input);
        self.host.viewport = [f64::from(self.canvas.client_width().max(1)), f64::from(self.canvas.client_height().max(1))];
        if !self.failed {
            match self.host.tick(elapsed) {
                Ok(n) => self.steps += u64::from(n),
                Err(e) => {
                    self.failed = true;
                    log_error(&format!("the game stopped: {e}"));
                    set_status(&format!("The game stopped: {e}"), true);
                }
            }
        }
        if self.host.take_mode_change() {
            let scene = self.host.mode_scene().to_owned();
            update_address(&scene);
            let _ = self.canvas.set_attribute("data-mode", &scene);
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
        let draws = match self.renderer.render(&target, &self.host.player) {
            Ok(stats) => stats.draws,
            Err(e) => {
                log_error(&format!("drawing the frame: {e}"));
                0
            }
        };
        self.queue.present(frame);
        self.frames += 1;
        let model = self.host.ui();
        if let Some(o) = self.overlay.as_mut() {
            o.show(&model, self.host.viewport);
        }
        let player = &self.host.player;
        let c = &self.canvas;
        let _ = c.set_attribute("data-frames", &self.frames.to_string());
        let _ = c.set_attribute("data-steps", &self.steps.to_string());
        let _ = c.set_attribute("data-draws", &draws.to_string());
        let _ = c.set_attribute("data-objects", &player.world.scene.objects.len().to_string());
        let _ = c.set_attribute("data-renderer", self.renderer.name());
        let _ = c.set_attribute("data-time-scale", &player.time_scale().to_string());
        let _ = c.set_attribute("data-paused", if player.paused { "true" } else { "false" });
        let _ = c.set_attribute("data-time", &format!("{:.4}", player.world.time));
        let _ = c.set_attribute("data-camera", &model.camera.source);
        let _ = c.set_attribute("data-selected", &model.info.as_ref().map_or_else(String::new, |i| i.name.clone()));
        let revision = player.hud.revision;
        if revision != self.hud_seen {
            self.hud_seen = revision;
            let text = player.hud.text();
            let _ = c.set_attribute("data-hud", &text);
            if let Some(h) = &self.hud {
                h.set_inner_text(&text);
                let _ = h.style().set_property("display", if text.is_empty() { "none" } else { "block" });
            }
        }
    }
}
