//! The text lines a closure logs, captured for the tests of the request span
//! and line.

use std::{
    io,
    sync::{Arc, Mutex},
};
use tracing::{Level, subscriber::with_default};
use tracing_subscriber::fmt::MakeWriter;

/// The bytes the text layout writes.
#[derive(Clone, Default)]
struct Captured(Arc<Mutex<Vec<u8>>>);

impl io::Write for Captured {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().expect("the capture is not poisoned").extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for Captured {
    type Writer = Captured;

    fn make_writer(&'a self) -> Captured {
        self.clone()
    }
}

/// The lines `run` logs at `max_level` and below, in the text layout without
/// timestamps or colours.
pub(crate) fn logged_lines(max_level: Level, run: impl FnOnce()) -> Vec<String> {
    let captured = Captured::default();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(captured.clone())
        .with_ansi(false)
        .without_time()
        .with_max_level(max_level)
        .finish();
    with_default(subscriber, run);
    let bytes = captured.0.lock().expect("the capture is not poisoned").clone();
    String::from_utf8(bytes).expect("the layout writes UTF-8").lines().map(str::to_owned).collect()
}
