//! Exact solid-body measurements for Play, in short batches on the browser compute worker.
use super::finish_measurement;
use crate::EngineError;

const BATCH: usize = 16;
pub const LIMIT: usize = 32 * 1024 * 1024;

/// Read native CAD records using the same kernel and inertia calculation as the editor.
pub fn run(mut bytes: &[u8]) -> Result<Vec<u8>, String> {
    if bytes.is_empty() || bytes.len() > LIMIT {
        return Err("invalid mass measurement batch".into());
    }
    let mut measured = Vec::new();
    while !bytes.is_empty() {
        if measured.len() == BATCH {
            return Err("too many bodies in mass measurement batch".into());
        }
        let (length, rest) = bytes.split_at_checked(4).ok_or("missing mass record length")?;
        let size = u32::from_le_bytes(length.try_into().map_err(|_| "invalid mass record length")?) as usize;
        let (native, tail) = rest.split_at_checked(size).ok_or("incomplete mass record")?;
        let body = solidcraft_kernel::decode_native_body(native).map_err(|e| e.to_string())?;
        let mass = solidcraft_kernel::measure_mass(&body).map(|m| (m.volume, m.centroid)).map_err(EngineError::from);
        measured.push(finish_measurement(&body, mass, None));
        bytes = tail;
    }
    serde_json::to_vec(&measured).map_err(|e| e.to_string())
}

#[cfg(target_arch = "wasm32")]
pub mod browser {
    use super::super::Shape;
    use super::*;
    use solidcraft_physics::shape_worker::browser::Submit;
    use std::{
        cell::RefCell,
        rc::Rc,
        sync::{Arc, mpsc},
    };

    thread_local! { static HOST: RefCell<Option<Rc<Submit>>> = RefCell::new(None); }

    pub fn install(submit: Rc<Submit>) {
        HOST.with(|host| *host.borrow_mut() = Some(submit));
    }

    pub(in crate::cmd) struct Job {
        _live: Arc<()>,
        rx: mpsc::Receiver<Result<Vec<u8>, String>>,
        count: usize,
    }

    impl Job {
        pub(in crate::cmd) fn poll(&self) -> Result<Option<Vec<Shape>>, String> {
            let bytes = match self.rx.try_recv() {
                Ok(result) => result?,
                Err(mpsc::TryRecvError::Empty) => return Ok(None),
                Err(_) => return Err("mass measurement worker disconnected".into()),
            };
            if bytes.len() > LIMIT {
                return Err("oversized mass measurement reply".into());
            }
            let shapes: Vec<Shape> = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
            if shapes.len() != self.count {
                return Err("incomplete mass measurement reply".into());
            }
            Ok(Some(shapes))
        }
    }

    pub(in crate::cmd) fn submit(state: &solidcraft_doc::ModelState, remaining: &[usize]) -> Result<Option<Job>, String> {
        let Some(send) = HOST.with(|host| host.borrow().clone()) else { return Ok(None) };
        let began = web_time::Instant::now();
        let mut bytes = Vec::new();
        let mut count = 0;
        for &index in remaining.iter().take(BATCH) {
            let Some(body) = state.bodies.get(index) else { break };
            // Sheets with a perforation need the document correction. Mesh bodies have no native B-rep record.
            if !body.is_closed() || state.surface_sheets.iter().any(|s| s.body == body.definition_name() && !s.perforations.is_empty()) {
                break;
            }
            let Ok(record) = solidcraft_kernel::encode_native_body(&body.body) else { break };
            if bytes.len().saturating_add(record.len()).saturating_add(4) > LIMIT {
                break;
            }
            bytes.extend_from_slice(&(record.len() as u32).to_le_bytes());
            bytes.extend_from_slice(&record);
            count += 1;
            if bytes.len() >= 1024 * 1024 || began.elapsed().as_millis() >= 4 {
                break;
            }
        }
        if count == 0 {
            return Ok(None);
        }
        let (tx, rx) = mpsc::channel();
        let live = Arc::new(());
        send(bytes, Arc::downgrade(&live), tx)?;
        Ok(Some(Job { _live: live, rx, count }))
    }
}
