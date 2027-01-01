//! A small logger: warnings and errors by default, more with `RUST_LOG=info` (or `debug`) on
//! native; the browser console on the web. Writes that fail (a closed pipe) are ignored.
use log::{Level, LevelFilter, Log, Metadata, Record};

struct PlayerLog {
    level: Level,
}

impl Log for PlayerLog {
    fn enabled(&self, metadata: &Metadata) -> bool {
        // The player's own messages at the chosen level; every crate's warnings and errors.
        (metadata.level() <= self.level && metadata.target().starts_with("solidcraft_player")) || metadata.level() <= Level::Warn
    }

    fn log(&self, record: &Record) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let line = format!("{}: {}", record.level(), record.args());
        #[cfg(target_arch = "wasm32")]
        {
            let v = wasm_bindgen::JsValue::from_str(&line);
            match record.level() {
                Level::Error => web_sys::console::error_1(&v),
                Level::Warn => web_sys::console::warn_1(&v),
                _ => web_sys::console::log_1(&v),
            }
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            use std::io::Write as _;
            let _ = writeln!(std::io::stderr(), "solidcraft-player: {line}");
        }
    }

    fn flush(&self) {}
}

/// The level `RUST_LOG` asks for (`error`, `warn`, `info`, `debug`, `trace`); warn otherwise.
pub fn level_from(spec: Option<&str>) -> Level {
    match spec.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
        Some("error") => Level::Error,
        Some("info") => Level::Info,
        Some("debug") => Level::Debug,
        Some("trace") => Level::Trace,
        _ => Level::Warn,
    }
}

/// Installs the logger once (a second call, or another logger already set, is ignored).
pub fn init() {
    #[cfg(not(target_arch = "wasm32"))]
    let level = level_from(std::env::var("RUST_LOG").ok().as_deref());
    #[cfg(target_arch = "wasm32")]
    let level = Level::Info;
    let logger: &'static PlayerLog = Box::leak(Box::new(PlayerLog { level }));
    if log::set_logger(logger).is_ok() {
        log::set_max_level(level.to_level_filter().max(LevelFilter::Warn));
    }
}
