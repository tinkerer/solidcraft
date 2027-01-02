//! Exact solid-body measurements for Play, in short batches on the browser compute worker.
use super::finish_measurement;
use crate::EngineError;

const BATCH: usize = 16;
pub const LIMIT: usize = 32 * 1024 * 1024;

/// Split a batch into its native solids. Each record describes a measurement
/// independently of the other bodies the editor happened to send in this frame.
pub fn records(mut bytes: &[u8]) -> Result<Vec<&[u8]>, String> {
    if bytes.is_empty() || bytes.len() > LIMIT {
        return Err("invalid mass measurement batch".into());
    }
    let mut records = Vec::new();
    while !bytes.is_empty() {
        if records.len() == BATCH {
            return Err("too many bodies in mass measurement batch".into());
        }
        let (length, rest) = bytes.split_at_checked(4).ok_or("missing mass record length")?;
        let size = u32::from_le_bytes(length.try_into().map_err(|_| "invalid mass record length")?) as usize;
        let (native, tail) = rest.split_at_checked(size).ok_or("incomplete mass record")?;
        records.push(native);
        bytes = tail;
    }
    Ok(records)
}

/// The worker reply for one solid, in the same representation as a batch member.
pub fn measure_record(native: &[u8]) -> Result<Vec<u8>, String> {
    let body = solidcraft_kernel::decode_native_body(native).map_err(|e| e.to_string())?;
    let mass = solidcraft_kernel::measure_mass(&body).map(|m| (m.volume, m.centroid)).map_err(EngineError::from);
    serde_json::to_vec(&finish_measurement(&body, mass, None)).map_err(|e| e.to_string())
}

/// Read native CAD records using the same kernel and inertia calculation as the editor.
pub fn run(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let measured = records(bytes)?.into_iter().map(measure_record).collect::<Result<Vec<_>, _>>()?;
    Ok(batch_reply(&measured))
}

pub fn batch_reply(measured: &[Vec<u8>]) -> Vec<u8> {
    let mut reply = vec![b'['];
    for (i, shape) in measured.iter().enumerate() {
        if i > 0 {
            reply.push(b',');
        }
        reply.extend_from_slice(shape);
    }
    reply.push(b']');
    reply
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
        /// Behind a lock only so the session holding the job stays `Sync`; one thread polls it.
        rx: std::sync::Mutex<mpsc::Receiver<Result<Vec<u8>, String>>>,
        count: usize,
    }

    impl Job {
        pub(in crate::cmd) fn poll(&self) -> Result<Option<Vec<Shape>>, String> {
            let received = self.rx.lock().map_err(|_| "mass measurement worker reply lost".to_string())?.try_recv();
            let bytes = match received {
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
        Ok(Some(Job { _live: live, rx: std::sync::Mutex::new(rx), count }))
    }
}
