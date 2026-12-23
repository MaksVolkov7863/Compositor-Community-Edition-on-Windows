use compositor_mcp::handle_jsonrpc_line;
use std::io::{self, BufRead, Write};

fn main() {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut out = io::BufWriter::new(stdout.lock());

    for line_res in stdin.lock().lines() {
        let Ok(line) = line_res else {
            break;
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(resp) = handle_jsonrpc_line(trimmed) {
            if let Ok(serialized) = serde_json::to_string(&resp) {
                if writeln!(out, "{serialized}").is_err() || out.flush().is_err() {
                    break;
                }
            }
        }
    }
}
