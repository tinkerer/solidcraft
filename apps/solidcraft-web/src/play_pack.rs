//! Published Play measurements and moving colliders for a hosted design.
//! A pack belongs to one web build. Each entry is addressed by the worker
//! operation and its exact input, so edits can still reuse unaffected parts.
use sha2::{Digest, Sha256};
use std::collections::HashMap;

const MAX_BYTES: usize = 32 * 1024 * 1024;
type Entries = HashMap<[u8; 32], std::rc::Rc<[u8]>>;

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
        if entries.insert(key.try_into().ok()?, value.into()).is_some() {
            return None;
        }
        records = tail;
    }
    records.is_empty().then_some(entries)
}

fn key(kind: u8, input: &[u8]) -> [u8; 32] {
    let mut hash = Sha256::new();
    hash.update([kind]);
    hash.update(input);
    hash.finalize().into()
}

fn lookup(entries: &Entries, kind: u8, input: &[u8]) -> Option<Vec<u8>> {
    entries.get(&key(kind, input)).map(|v| v.to_vec())
}

#[cfg(target_arch = "wasm32")]
pub mod browser {
    use super::*;
    use solidcraft_engine::cmd::mass_properties::play_worker;
    use solidcraft_engine::{Session, doc::blob::Blob};
    use std::{cell::RefCell, rc::Rc};
    use wasm_bindgen::JsCast;
    use wasm_bindgen_futures::{JsFuture, spawn_local};

    use solidcraft_engine::shape_worker::browser::{self as shapes, Cooked};
    const GROUND_BUDGET: usize = 20 * 1024 * 1024;
    #[derive(Default)]
    struct Warm {
        pending: Vec<([u8; 32], Rc<[u8]>)>,
        opening: Option<(Blob, Entries)>,
        shapes: HashMap<[u8; 32], Cooked>,
    }
    thread_local! {static WARM:RefCell<Warm>=RefCell::default();}
    pub fn warm() {
        if let Some(blob) = solidcraft_engine::OpenSteps::take_opening_play_data() {
            let entries = BUILD.with(|build| parse(&blob, build.as_deref()?)).unwrap_or_default();
            WARM.with_borrow_mut(|w| {
                // Use a stable order on every open. Bound memory even for crafted tiny binary records.
                let mut pending: Vec<_> = entries
                    .iter()
                    .filter(|(_, v)| v.starts_with(shapes::GROUND_TAG) || v.first().is_some_and(|b| *b <= 64))
                    .map(|(k, v)| (*k, v.clone()))
                    .collect();
                pending.sort_unstable_by_key(|(k, _)| *k);
                *w = Warm { pending, opening: Some((blob, entries)), shapes: HashMap::new() };
            });
        }
        WARM.with_borrow_mut(|w| {
            if w.pending.is_empty() {
                return;
            }
            let Some(clock) = web_sys::window().and_then(|w| w.performance()) else { return };
            let began = clock.now();
            while clock.now() - began < 5.0 {
                let Some((key, value)) = w.pending.pop() else { break };
                if !w.shapes.contains_key(&key)
                    && let Some(shape) = shapes::restore_shape(&value)
                {
                    w.shapes.insert(key, shape);
                }
            }
        });
    }

    #[derive(Default)]
    struct Cache {
        document: String,
        source: Option<Blob>,
        entries: Entries,
        bytes: usize,
        changed: bool,
        ground_bytes: usize,
    }
    thread_local! {
        static CACHE: RefCell<Cache> = RefCell::default();
        static BUILD: Option<String> = build_name();
    }

    fn build_name() -> Option<String> {
        let href = web_sys::window()?.document()?.query_selector("link[rel='modulepreload'][href*='solidcraft-web']").ok()??.get_attribute("href")?;
        let name = href.rsplit('/').next()?;
        let hash = name.strip_prefix("solidcraft-web-")?.strip_suffix(".js")?;
        (hash.len() >= 8 && hash.bytes().all(|c| c.is_ascii_hexdigit())).then(|| name.to_owned())
    }

    // Blob clones share storage across undo and session snapshots.
    fn same(a: Option<&Blob>, b: Option<&Blob>) -> bool {
        match (a, b) {
            (Some(a), Some(b)) => std::ptr::eq(a.as_bytes(), b.as_bytes()),
            (None, None) => true,
            _ => false,
        }
    }

    pub fn sync(s: &mut Session) {
        BUILD.with(|build| {
            let Some(build) = build else { return };
            CACHE.with_borrow_mut(|cache| {
                let source = s.doc.play_preparation.as_ref();
                if cache.document != s.document_id || !same(cache.source.as_ref(), source) {
                    let entries = source
                        .and_then(|blob| {
                            WARM.with_borrow_mut(|w| {
                                if !w.opening.as_ref().is_some_and(|(opened, _)| same(Some(opened), Some(blob))) {
                                    return None;
                                }
                                w.opening.take().map(|(_, entries)| entries)
                            })
                            .or_else(|| parse(blob, build))
                        })
                        .unwrap_or_default();
                    let bytes = entries.values().map(|v| 36 + v.len()).sum();
                    let ground_bytes = entries.values().filter(|v| v.starts_with(shapes::GROUND_TAG)).map(|v| v.len()).sum();
                    *cache = Cache { ground_bytes, document: s.document_id.clone(), source: source.cloned(), entries, bytes, changed: false };
                }
                if cache.changed && s.playing() && !s.read_only && !s.provisional {
                    let mut pack = Vec::with_capacity(76 + cache.bytes);
                    pack.extend_from_slice(b"SCPLAY01");
                    pack.extend(Sha256::digest(build.as_bytes()));
                    pack.extend((cache.entries.len() as u32).to_le_bytes());
                    let mut entries: Vec<_> = cache.entries.iter().collect();
                    entries.sort_unstable_by_key(|(k, _)| *k);
                    for (key, value) in entries {
                        pack.extend(key);
                        pack.extend((value.len() as u32).to_le_bytes());
                        pack.extend_from_slice(value);
                    }
                    pack.extend(Sha256::digest(&pack));
                    let blob = Blob::from(pack);
                    s.doc_mut().play_preparation = Some(blob.clone());
                    cache.source = Some(blob);
                    cache.changed = false;
                }
            });
        });
    }

    fn remember(key: [u8; 32], value: &[u8]) {
        if !(1..=1024 * 1024).contains(&value.len()) {
            return;
        }
        CACHE.with_borrow_mut(|c| {
            let ground = value.starts_with(shapes::GROUND_TAG);
            if ground && c.ground_bytes + value.len() > GROUND_BUDGET {
                return;
            }
            if c.bytes + 36 + value.len() + 76 > MAX_BYTES || c.entries.len() >= 16384 || c.entries.contains_key(&key) {
                return;
            }
            if ground {
                c.ground_bytes += value.len();
            }
            c.bytes += 36 + value.len();
            c.changed = true;
            c.entries.insert(key, value.into());
        });
    }

    pub enum RequestKeys {
        Mass(String, Vec<[u8; 32]>),
        Collider(String, [u8; 32]),
    }
    impl RequestKeys {
        pub fn mass(input: &[u8]) -> Self {
            Self::Mass(
                CACHE.with_borrow(|c| c.document.clone()),
                play_worker::records(input).unwrap_or_default().iter().map(|r| key(10, r)).collect(),
            )
        }
        pub fn collider(input: &[u8]) -> Self {
            Self::Collider(CACHE.with_borrow(|c| c.document.clone()), key(8, input))
        }
        pub fn record(self, value: &[u8]) {
            let (Self::Collider(owner, _) | Self::Mass(owner, _)) = &self;
            if !CACHE.with_borrow(|c| c.document == *owner) {
                return;
            }
            match self {
                Self::Collider(_, key) => remember(key, value),
                Self::Mass(_, keys) => {
                    // Keep the worker's numeric JSON verbatim, including the inertia tensor.
                    if let Ok(parts) = serde_json::from_slice::<Vec<&serde_json::value::RawValue>>(value)
                        && keys.len() == parts.len()
                    {
                        for (key, part) in keys.into_iter().zip(parts) {
                            remember(key, part.get().as_bytes());
                        }
                    }
                }
            }
        }
    }
    pub fn install_contacts() {
        shapes::install_shapes(
            Rc::new(|kind, input| {
                let id = key(kind, input);
                let id = if kind == 14 { CACHE.with_borrow(|c| c.entries.get(&id)?.strip_prefix(b"SCM1")?.try_into().ok())? } else { id };
                let warm = WARM.with_borrow(|w| w.shapes.get(&id).cloned());
                if warm.is_some() || kind == 8 {
                    return warm;
                }
                CACHE.with_borrow(|c| shapes::restore_shape(c.entries.get(&id)?))
            }),
            Rc::new(|input, shape| {
                let id = key(13, input);
                if CACHE.with_borrow(|c| c.ground_bytes >= GROUND_BUDGET || c.entries.contains_key(&id)) {
                    return;
                }
                if let Some(bytes) = shapes::encode_ground(shape) {
                    remember(id, &bytes)
                }
            }),
            Rc::new(|recipe, input| {
                let mut value = [0u8; 36];
                value[..4].copy_from_slice(b"SCM1");
                value[4..].copy_from_slice(&key(8, input));
                remember(key(14, recipe), &value);
            }),
        );
        solidcraft_engine::shape_worker::browser::install_contacts(
            Rc::new(|digest| CACHE.with_borrow(|c| serde_json::from_slice(&lookup(&c.entries, 12, digest)?).ok())),
            Rc::new(|digest, pairs| {
                if let Ok(bytes) = serde_json::to_vec(pairs) {
                    remember(key(12, digest), &bytes);
                }
            }),
        );
    }
    pub fn mass(input: &[u8]) -> Option<Vec<u8>> {
        CACHE.with_borrow(|cache| {
            let entries = &cache.entries;
            let items = play_worker::records(input).ok()?.into_iter().map(|r| lookup(entries, 10, r)).collect::<Option<Vec<_>>>()?;
            Some(play_worker::batch_reply(&items))
        })
    }

    pub fn collider(input: &[u8]) -> Option<Vec<u8>> {
        CACHE.with_borrow(|cache| lookup(&cache.entries, 8, input))
    }
    pub fn for_legacy_link(link: &str, document: String) {
        let Some(window) = web_sys::window() else { return };
        let Some(base) = window.location().href().ok().and_then(|s| url::Url::parse(&s).ok()) else { return };
        let Some(models) = base.join("./models/").ok() else { return };
        let Some(mut url) = window.location().origin().ok().and_then(|origin| crate::design_url(link, &origin).ok()) else { return };
        if url.origin() != models.origin() || !url.path().starts_with(models.path()) || !url.path().ends_with(".sc") || url.query().is_some() {
            return;
        }
        url.set_path(&format!("{}.play", url.path()));
        url.set_fragment(None);
        let Some(build) = BUILD.with(Clone::clone) else { return };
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
                CACHE.with_borrow_mut(|cache| {
                    if cache.document == document && cache.source.is_none() && cache.entries.is_empty() {
                        cache.bytes = entries.values().map(|v| 36 + v.len()).sum();
                        cache.entries = entries;
                        cache.changed = true;
                    }
                });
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
