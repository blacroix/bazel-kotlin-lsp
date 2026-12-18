//! The server for a folder of library sources the proxy wrote. After a restart Zed starts a server in each folder
//! holding an open file, and kotlin-lsp would run there without a model; this one offers nothing and starts
//! nothing.

use std::io::{self, BufReader, Read, Write};

use bkl_lsp::{read_message, write_message};
use serde_json::{Value, json};

/// Answers until `exit` or the end of input; returns the exit code LSP asks for.
pub fn serve_idle(input: impl Read, mut output: impl Write) -> io::Result<i32> {
    let mut reader = BufReader::new(input);
    let mut shut_down = false;
    while let Some(msg) = read_message(&mut reader)? {
        let method = msg.get("method").and_then(Value::as_str);
        let Some(id) = msg.get("id").filter(|_| method.is_some()) else {
            if method == Some("exit") {
                return Ok(if shut_down { 0 } else { 1 });
            }
            continue;
        };
        let reply = match method {
            Some("initialize") => json!({"jsonrpc": "2.0", "id": id, "result": {
                "capabilities": {},
                "serverInfo": {"name": "bazel-kotlin-lsp (library sources)"},
            }}),
            Some("shutdown") => {
                shut_down = true;
                json!({"jsonrpc": "2.0", "id": id, "result": null})
            }
            _ => json!({"jsonrpc": "2.0", "id": id, "error": {
                "code": -32601,
                "message": "library sources are served by the workspace's own server",
            }}),
        };
        write_message(&mut output, &reply)?;
        output.flush()?;
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use bkl_lsp::write_message;

    fn run(messages: &[Value]) -> (i32, Vec<Value>) {
        let mut input = Vec::new();
        for m in messages {
            write_message(&mut input, m).unwrap();
        }
        let mut out = Vec::new();
        let code = serve_idle(input.as_slice(), &mut out).unwrap();
        let mut r = io::Cursor::new(out);
        let mut replies = Vec::new();
        while let Some(m) = read_message(&mut r).unwrap() {
            replies.push(m);
        }
        (code, replies)
    }

    #[test]
    fn answers_the_lifecycle_and_refuses_the_rest() {
        let (code, replies) = run(&[
            json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}}),
            json!({"jsonrpc": "2.0", "method": "initialized", "params": {}}),
            json!({"jsonrpc": "2.0", "id": "h", "method": "textDocument/hover", "params": {}}),
            json!({"jsonrpc": "2.0", "id": 2, "method": "shutdown"}),
            json!({"jsonrpc": "2.0", "method": "exit"}),
        ]);
        assert_eq!(code, 0);
        assert_eq!(replies.len(), 3, "{replies:#?}");
        assert_eq!(replies[0]["id"], 1);
        assert_eq!(replies[0]["result"]["capabilities"], json!({}));
        assert_eq!(replies[1]["id"], "h");
        assert_eq!(replies[1]["error"]["code"], -32601);
        assert_eq!(
            replies[2],
            json!({"jsonrpc": "2.0", "id": 2, "result": null})
        );
    }

    #[test]
    fn exit_without_shutdown_is_an_error() {
        let (code, _) = run(&[json!({"jsonrpc": "2.0", "method": "exit"})]);
        assert_eq!(code, 1);
    }
}
