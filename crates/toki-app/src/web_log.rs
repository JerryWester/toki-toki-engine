//! The log of the browser version: its console. Lines can be kept back, for
//! work that may turn out to be in vain.

use std::cell::RefCell;

use log::{Level, LevelFilter, Log, Metadata, Record};

thread_local! {
    static KEPT: RefCell<Option<Vec<Line>>> = const { RefCell::new(None) };
}

pub struct Line {
    level: Level,
    text: String,
}

struct Console;

impl Log for Console {
    fn enabled(&self, metadata: &Metadata) -> bool {
        metadata.level() <= Level::Info
    }

    fn log(&self, record: &Record) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let is_kept = KEPT.with_borrow_mut(|kept| {
            let Some(kept) = kept else {
                return false;
            };
            kept.push(Line {
                level: record.level(),
                text: record.args().to_string(),
            });
            true
        });
        if !is_kept {
            console_log::log(record);
        }
    }

    fn flush(&self) {}
}

pub fn init() {
    if log::set_logger(&Console).is_ok() {
        log::set_max_level(LevelFilter::Info);
    }
}

/// Keeps back what `work` says.
pub fn kept<T>(work: impl FnOnce() -> T) -> (T, Vec<Line>) {
    KEPT.set(Some(Vec::new()));
    let result = work();
    (result, KEPT.take().unwrap_or_default())
}

pub fn say(lines: Vec<Line>) {
    for Line { level, text } in lines {
        log::log!(level, "{text}");
    }
}
