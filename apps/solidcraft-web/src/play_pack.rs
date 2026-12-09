//! Published Play measurements and moving colliders for a hosted design.
//! A pack belongs to one web build. Each entry is addressed by the worker
//! operation and its exact input, so edits can still reuse unaffected parts.
use sha2::{Digest, Sha256};
use std::collections::HashMap;

const MAX_BYTES: usize = 32 * 1024 * 1024;
type Entries = HashMap<[u8; 32], Vec<u8>>;

fn parse(bytes: &[u8], build: &str) -> Option<Entries> {
    if bytes.len() > MAX_BYTES {
        return None;
    }
    let (contents, checksum) = bytes.split_at_checked(bytes.len().checked_sub(32)?)?;
    if checksum != &Sha256::digest(contents)[..] {
        return None;
    }
    let (version, records) = contents.strip_prefix(b"SCPLAY01")?.split_at_checked(32)?;
    if version != &Sha256::digest(build.as_bytes())[..] {
        return None;
    }
    let (count, mut records) = records.split_at_checked(4)?;
    let count = u32::from_le_bytes(count.try_into().ok()?);
    if count == 0 || count > 16_384 {
        return None;
    }
    let mut entries = HashMap::new();
    for _ in 0..count {
        let (key, tail) = records.split_at_checked(32)?;
        let (size, tail) = tail.split_at_checked(4)?;
        let size = u32::from_le_bytes(size.try_into().ok()?) as usize;
        if !(1..=1024 * 1024).contains(&size) {
            return None;
        }
        let (value, tail) = tail.split_at_checked(size)?;
        if entries.insert(key.try_into().ok()?, value.to_vec()).is_some() {
            return None;
        }
        records = tail;
    }
    records.is_empty().then_some(entries)
}

fn lookup(entries: &Entries, kind: u8, input: &[u8]) -> Option<Vec<u8>> {
    let mut hash = Sha256::new();
    hash.update([kind]);
    hash.update(input);
    let key: [u8; 32] = hash.finalize().into();
    entries.get(&key).cloned()
}

#[cfg(target_arch = "wasm32")]
pub mod browser {
    use super::*;
    use solidcraft_engine::cmd::mass_properties::play_worker;
    use std::{
        cell::{OnceCell, RefCell},
        rc::Rc,
    };
    use wasm_bindgen::JsCast;
    use wasm_bindgen_futures::{JsFuture, spawn_local};

    thread_local! {
        static CURRENT: RefCell<Rc<OnceCell<Entries>>> = RefCell::default();
    }

    pub fn mass(input: &[u8]) -> Option<Vec<u8>> {
        CURRENT.with_borrow(|slot| {
            let entries = slot.get()?;
            let items = play_worker::records(input).ok()?.into_iter().map(|r| lookup(entries, 10, r)).collect::<Option<Vec<_>>>()?;
            Some(play_worker::batch_reply(&items))
        })
    }

    pub fn collider(input: &[u8]) -> Option<Vec<u8>> {
        CURRENT.with_borrow(|slot| lookup(slot.get()?, 8, input))
    }

    pub fn for_link(link: &str) {
        // A late response to an earlier open cannot replace the current pack.
        let slot = Rc::new(OnceCell::new());
        CURRENT.with(|current| current.replace(slot.clone()));
        let Some(window) = web_sys::window() else { return };
        let Some(base) = window.location().href().ok().and_then(|s| url::Url::parse(&s).ok()) else { return };
        let Some(models) = base.join("./models/").ok() else { return };
        let Some(mut url) = window.location().origin().ok().and_then(|origin| crate::design_url(link, &origin).ok()) else { return };
        if url.origin() != models.origin() || !url.path().starts_with(models.path()) || !url.path().ends_with(".sc") || url.query().is_some() {
            return;
        }
        url.set_path(&format!("{}.play", url.path()));
        url.set_fragment(None);
        let Some(script) = window
            .document()
            .and_then(|d| d.query_selector("link[rel='modulepreload'][href*='solidcraft-web']").ok().flatten())
            .and_then(|e| e.get_attribute("href"))
        else {
            return;
        };
        let Some(build) = script.rsplit('/').next() else { return };
        let Some(hash) = build.strip_prefix("solidcraft-web-").and_then(|s| s.strip_suffix(".js")) else { return };
        if hash.len() < 8 || !hash.bytes().all(|c| c.is_ascii_hexdigit()) {
            return;
        }
        let build = build.to_owned();
        spawn_local(async move {
            let Ok(value) = JsFuture::from(window.fetch_with_str(url.as_str())).await else { return };
            let Ok(response) = value.dyn_into::<web_sys::Response>() else { return };
            if !response.ok() || response.redirected() {
                return;
            }
            let Some(stream) = response.body() else { return };
            let Ok(reader) = stream.get_reader().dyn_into::<web_sys::ReadableStreamDefaultReader>() else { return };
            let Ok(bytes) = crate::linked::read(&reader, MAX_BYTES).await else {
                let _ = reader.cancel();
                return;
            };
            if let Some(entries) = parse(&bytes, &build) {
                let _ = slot.set(entries);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_only_matching_build_inputs_and_complete_records() {
        let mut pack = b"SCPLAY01".to_vec();
        pack.extend(Sha256::digest(b"build.js"));
        pack.extend(1u32.to_le_bytes());
        pack.extend(Sha256::digest([8, 1, 2]));
        pack.extend(3u32.to_le_bytes());
        pack.extend_from_slice(b"fit");
        pack.extend(Sha256::digest(&pack));
        let entries = parse(&pack, "build.js").unwrap();
        assert_eq!(lookup(&entries, 8, &[1, 2]).as_deref(), Some(b"fit".as_slice()));
        assert!(lookup(&entries, 10, &[1, 2]).is_none());
        assert!(lookup(&entries, 8, &[1]).is_none());
        assert!(parse(&pack, "new.js").is_none());
        pack[50] ^= 1;
        assert!(parse(&pack, "build.js").is_none());
        assert!(parse(&pack[..40], "build.js").is_none());
    }
}
