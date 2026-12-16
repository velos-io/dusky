use dusky_core::traits::OutputSink;

pub struct TerminalSink;

impl TerminalSink {
    pub fn new() -> Self {
        Self
    }
}

impl OutputSink for TerminalSink {
    fn write_line(&self, line: &str) {
        println!("{}", line);
    }

    fn write_err(&self, line: &str) {
        eprintln!("{}", line);
    }
}
