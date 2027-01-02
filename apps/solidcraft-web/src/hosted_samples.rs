//! Samples a host serves beside the app: `samples.json` next to the page, when there is one, lists
//! designs (by link) the Start page shows after the built-in samples.
use std::{cell::RefCell, rc::Rc};

use solidcraft_ui_egui::{SolveApp, home::HostedSample};
use wasm_bindgen::JsCast as _;
use wasm_bindgen_futures::{JsFuture, spawn_local};

/// The list's file, beside the page.
const LIST: &str = "samples.json";
/// The most the list and one picture may be, in bytes.
const MAX_LIST: usize = 64 * 1024;
const MAX_PICTURE: usize = 4 * 1024 * 1024;

#[derive(Default)]
pub struct Hosted {
    list: Rc<RefCell<Option<Vec<HostedSample>>>>,
    pictures: Rc<RefCell<Vec<(usize, Vec<u8>)>>>,
}

impl Hosted {
    /// Asks for the list, then for each sample's picture.
    pub fn start(ctx: &egui::Context) -> Self {
        let hosted = Self::default();
        let (list, pictures, ctx) = (hosted.list.clone(), hosted.pictures.clone(), ctx.clone());
        spawn_local(async move {
            // No list is the usual case: nothing to show, and nothing to say.
            let Some(samples) = fetch_list().await else { return };
            let wanted: Vec<(usize, String)> = samples.iter().enumerate().filter_map(|(i, s)| s.picture.clone().map(|p| (i, p))).collect();
            *list.borrow_mut() = Some(samples);
            ctx.request_repaint();
            for (i, picture) in wanted {
                if let Some(bytes) = fetch_bytes(&picture, MAX_PICTURE).await {
                    pictures.borrow_mut().push((i, bytes));
                    ctx.request_repaint();
                }
            }
        });
        hosted
    }

    /// Hands what has arrived to the Start page.
    pub fn tick(&self, app: &mut SolveApp, ctx: &egui::Context) {
        if let Some(samples) = self.list.borrow_mut().take() {
            solidcraft_ui_egui::home::set_hosted_samples(app, samples);
        }
        for (i, png) in self.pictures.borrow_mut().drain(..) {
            solidcraft_ui_egui::home::set_hosted_picture(app, ctx, i, png);
        }
    }
}

async fn fetch_list() -> Option<Vec<HostedSample>> {
    let window = web_sys::window()?;
    let base = window.location().href().ok()?;
    let url = url::Url::parse(&base).ok()?.join(LIST).ok()?;
    let bytes = fetch_bytes(url.as_str(), MAX_LIST).await?;
    match serde_json::from_slice::<Vec<HostedSample>>(&bytes) {
        Ok(samples) => Some(samples),
        Err(e) => {
            log::warn!("{LIST}: {e}");
            None
        }
    }
}

/// The bytes at `value` (the page's own origin or HTTPS), when there are at most `most`.
async fn fetch_bytes(value: &str, most: usize) -> Option<Vec<u8>> {
    let window = web_sys::window()?;
    let origin = window.location().origin().ok()?;
    let url = if value.starts_with("http://") || value.starts_with("https://") || value.starts_with('/') {
        crate::design_url(value, &origin).ok()?
    } else {
        // Beside the page.
        let base = url::Url::parse(&window.location().href().ok()?).ok()?;
        crate::design_url(base.join(value).ok()?.as_str(), &origin).ok()?
    };
    let response = JsFuture::from(window.fetch_with_str(url.as_str())).await.ok()?;
    let response: web_sys::Response = response.dyn_into().ok()?;
    if !response.ok() {
        return None;
    }
    let buffer = JsFuture::from(response.array_buffer().ok()?).await.ok()?;
    let bytes = js_sys::Uint8Array::new(&buffer);
    (bytes.length() as usize <= most).then(|| bytes.to_vec())
}
