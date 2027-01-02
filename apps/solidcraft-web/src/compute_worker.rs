//! The Forms compute worker: the app's own wasm, run in a dedicated worker.
//!
//! `compute-worker.js` loads the page's wasm-bindgen script and instantiates the page's compiled
//! wasm in a worker (`form_check_worker.rs` starts it), so the browser downloads and compiles the
//! app once. Its `main` comes here first: in a worker this answers the page's Form CAD checks,
//! combined previews and transforms, and never builds the UI or asks for a GPU.

use solidcraft_engine::forms_prototype::BrowserTransform;
use solidcraft_engine::forms_prototype::validation::BrowserCheck;
use solidcraft_ui_egui::forms_prototype::BrowserPreview;
use solidcraft_ui_egui::preview::BrowserGearPreview;
use solidcraft_web::{Kind, frame, frame_bytes, read};
use wasm_bindgen::{JsCast, closure::Closure};
use web_sys::{DedicatedWorkerGlobalScope, MessageEvent};

/// Run as the compute worker when this wasm was started in a dedicated worker; false in a page.
pub(crate) fn start() -> bool {
    let Ok(scope) = js_sys::global().dyn_into::<DedicatedWorkerGlobalScope>() else { return false };
    wasm_bindgen_futures::spawn_local(async move {
        let cache = crate::play_cache::browser::open(&scope).await;
        let mirror = std::rc::Rc::new(std::cell::RefCell::new(solidcraft_engine::browser_ahead::Mirror::default()));
        let reply = scope.clone();
        let receive = Closure::<dyn FnMut(MessageEvent)>::new(move |event: MessageEvent| {
            let bytes = frame_bytes(event.data());
            let reply = reply.clone();
            let cache = cache.clone();
            let mirror = mirror.clone();
            wasm_bindgen_futures::spawn_local(async move {
                let output = response(bytes, cache.as_ref(), &mirror).await.or_else(|_| frame(Kind::Failed, 0, &[]));
                if let Ok(bytes) = output
                    && reply.post_message(&js_sys::Uint8Array::from(bytes.as_slice())).is_ok()
                {
                    return;
                }
                reply.close();
            });
        })
        .into_js_value();
        scope.set_onmessage(Some(receive.unchecked_ref()));
        if let Ok(ready) = frame(Kind::Ready, 0, &[])
            && scope.post_message(&js_sys::Uint8Array::from(ready.as_slice())).is_ok()
        {
            return;
        }
        scope.close();
    });
    true
}

async fn response(
    bytes: Result<Vec<u8>, &'static str>,
    cache: Option<&web_sys::FileSystemDirectoryHandle>,
    mirror: &std::cell::RefCell<solidcraft_engine::browser_ahead::Mirror>,
) -> Result<Vec<u8>, String> {
    let bytes = bytes.map_err(str::to_owned)?;
    let (kind, id, input) = read(&bytes).map_err(str::to_owned)?;
    let (kind, response) = match kind {
        Kind::Mesh => (Kind::Meshed, solidcraft_web::mesh_wire::generate(input).ok_or("invalid mesh batch")?),
        Kind::Ahead => (Kind::Aheaded, mirror.borrow_mut().answer(input).map_err(|error| error.to_string())?),
        Kind::Mass | Kind::Collider if let Some(dir) = cache => {
            let response = crate::play_cache::browser::run(dir, kind, input).await?;
            (if kind == Kind::Mass { Kind::MassReady } else { Kind::ColliderReady }, response)
        }
        Kind::Mass => (Kind::MassReady, solidcraft_engine::cmd::mass_properties::play_worker::run(input)?),
        Kind::Collider => (Kind::ColliderReady, solidcraft_engine::shape_worker::run(input)?),
        Kind::Check => (Kind::Checked, BrowserCheck::run(input).map_err(|error| error.to_string())?),
        Kind::Preview => (Kind::Previewed, BrowserPreview::run(input)?),
        Kind::Transform => (Kind::Transformed, BrowserTransform::run(input).map_err(|error| error.to_string())?),
        Kind::Gear => (Kind::GearPreviewed, BrowserGearPreview::run(input)?),
        _ => return Err("unexpected Form CAD worker request".into()),
    };
    frame(kind, id, &response).map_err(str::to_owned)
}
