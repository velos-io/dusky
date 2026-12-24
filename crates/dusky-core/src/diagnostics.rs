use std::io::Write;
use std::sync::{Arc, RwLock};

use crate::traits::OutputSink;

static DIAGNOSTIC_SINK: RwLock<Option<Arc<dyn OutputSink>>> = RwLock::new(None);

pub fn set_diagnostic_sink(sink: Option<Arc<dyn OutputSink>>) {
    let mut guard = DIAGNOSTIC_SINK.write().unwrap_or_else(|e| e.into_inner());
    *guard = sink;
}

pub fn emit(message: &str) {
    let sink = DIAGNOSTIC_SINK
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    if let Some(sink) = sink {
        sink.write_err(message);
    } else {
        let _ = writeln!(std::io::stderr(), "{message}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::traits::BufferSink;

    #[test]
    fn test_diagnostic_sink_captures_emitted_messages() {
        let buf = Arc::new(BufferSink::new());
        set_diagnostic_sink(Some(buf.clone()));
        emit("dusky: test diagnostic line");
        set_diagnostic_sink(None);
        assert!(buf
            .err_lines()
            .iter()
            .any(|l| l == "dusky: test diagnostic line"));
    }
}
