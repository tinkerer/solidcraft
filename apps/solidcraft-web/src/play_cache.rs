//! Disposable, browser-local Play preparation results. A bounded set of slots lets
//! changed geometry replace old entries without maintaining a cross-tab index.
use sha2::{Digest, Sha256};

const MAX_VALUE: usize = 64 * 1024;
const HEADER: usize = 64;

/// Include the build, operation and all serialized inputs. Collider inputs include
/// the mesh, units, fit mode and piece limit. Mass inputs describe one native solid.
fn key(operation: u8, input: &[u8]) -> [u8; 32] {
    let mut hash = Sha256::new();
    hash.update(b"solidcraft-play-preparation-v1");
    hash.update(env!("CARGO_PKG_VERSION"));
    hash.update(env!("SOLIDCRAFT_COMMIT"));
    hash.update([operation]);
    hash.update(input);
    hash.finalize().into()
}

fn slot(key: &[u8; 32]) -> String {
    // 8192 bounded files, at most 512 MiB of payload even across app upgrades.
    format!("{:04x}", u16::from_be_bytes([key[0], key[1]]) >> 3)
}

fn entry(key: &[u8; 32], bytes: &[u8]) -> Option<Vec<u8>> {
    if bytes.len() > MAX_VALUE || bytes.is_empty() {
        return None;
    }
    let mut record = Vec::with_capacity(HEADER + bytes.len());
    record.extend_from_slice(key);
    record.extend_from_slice(&Sha256::digest(bytes));
    record.extend_from_slice(bytes);
    Some(record)
}

fn payload<'a>(key: &[u8; 32], record: &'a [u8]) -> Option<&'a [u8]> {
    let (header, bytes) = record.split_at_checked(HEADER)?;
    let (identity, sum) = header.split_at(32);
    (identity == key && !bytes.is_empty() && bytes.len() <= MAX_VALUE && sum == &Sha256::digest(bytes)[..]).then_some(bytes)
}

#[cfg(target_arch = "wasm32")]
pub mod browser {
    use super::*;
    use crate::files::{file_handle, write_handle};
    use js_sys::{Reflect, Uint8Array};
    use solidcraft_engine::{cmd::mass_properties::play_worker, shape_worker};
    use solidcraft_web::Kind;
    use wasm_bindgen::JsCast;
    use wasm_bindgen_futures::JsFuture;
    use web_sys::{DedicatedWorkerGlobalScope, File, FileSystemDirectoryHandle, FileSystemGetDirectoryOptions, StorageManager};

    /// Called once for the physics worker. Embedded editors omit the worker name
    /// because they promise to leave nothing in browser storage.
    pub async fn open(scope: &DedicatedWorkerGlobalScope) -> Option<FileSystemDirectoryHandle> {
        let name = scope.name();
        if !matches!(name.as_str(), "solidcraft-play-cache-" | "solidcraft-play-cache-rc" | "solidcraft-play-cache-edge") {
            return None;
        }
        let navigator = Reflect::get(scope, &"navigator".into()).ok()?;
        let storage: StorageManager = Reflect::get(&navigator, &"storage".into()).ok()?.dyn_into().ok()?;
        if !Reflect::get(&storage, &"getDirectory".into()).ok()?.is_function() {
            return None;
        }
        let root: FileSystemDirectoryHandle = JsFuture::from(storage.get_directory()).await.ok()?.dyn_into().ok()?;
        let options = FileSystemGetDirectoryOptions::new();
        options.set_create(true);
        JsFuture::from(root.get_directory_handle_with_options(&name, &options)).await.ok()?.dyn_into().ok()
    }

    async fn read(dir: &FileSystemDirectoryHandle, name: &str, key: &[u8; 32]) -> Option<Vec<u8>> {
        let handle = file_handle(dir, name, false).await.ok()?;
        let file: File = JsFuture::from(handle.get_file()).await.ok()?.dyn_into().ok()?;
        if file.size() > (HEADER + MAX_VALUE) as f64 {
            return None;
        }
        let buffer = JsFuture::from(file.array_buffer()).await.ok()?;
        payload(key, &Uint8Array::new(&buffer).to_vec()).map(<[u8]>::to_vec)
    }

    async fn reuse(
        dir: &FileSystemDirectoryHandle,
        operation: u8,
        input: &[u8],
        compute: fn(&[u8]) -> Result<Vec<u8>, String>,
    ) -> Result<Vec<u8>, String> {
        let key = key(operation, input);
        let name = slot(&key);
        if let Some(bytes) = read(dir, &name, &key).await {
            return Ok(bytes);
        }
        let result = compute(input)?;
        if let Some(record) = entry(&key, &result)
            && let Ok(file) = file_handle(dir, &name, true).await
        {
            // OPFS commits on close. Quota errors or another tab replacing the
            // same slot never prevent the freshly computed result from playing.
            let _ = write_handle(&file, &record).await;
        }
        Ok(result)
    }

    pub async fn run(dir: &FileSystemDirectoryHandle, kind: Kind, input: &[u8]) -> Result<Vec<u8>, String> {
        match kind {
            Kind::Collider => reuse(dir, 1, input, shape_worker::run).await,
            Kind::Mass => {
                let mut measured = Vec::new();
                for native in play_worker::records(input)? {
                    measured.push(reuse(dir, 2, native, play_worker::measure_record).await?);
                }
                Ok(play_worker::batch_reply(&measured))
            }
            _ => Err("unexpected Play preparation request".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn storage_reuses_only_intact_results_for_identical_inputs() {
        let first = key(1, b"mesh and fitting options");
        let record = entry(&first, b"convex pieces").unwrap();
        assert_eq!(payload(&first, &record), Some(b"convex pieces".as_slice()));
        assert!(payload(&key(2, b"mesh and fitting options"), &record).is_none());
        assert!(payload(&key(1, b"changed input"), &record).is_none());
        let mut collision = first;
        collision[31] ^= 1;
        assert_eq!(slot(&collision), slot(&first));
        assert!(payload(&collision, &record).is_none());
        assert!(payload(&first, &record[..HEADER - 1]).is_none());
        let mut corrupt = record;
        corrupt[HEADER] ^= 1;
        assert!(payload(&first, &corrupt).is_none());
        assert!(entry(&first, &vec![0; MAX_VALUE + 1]).is_none());
    }
}
