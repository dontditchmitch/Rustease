//! A very small Language Server Protocol client, used only for completion.

use std::collections::HashMap;
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use crate::assist::json::{self, quote, Value};
use crate::text::syntax::Lang;

pub struct Item {
    pub label: String,
    pub insert: String,
    pub filter: String,
}

struct Client {
    child: Child,
    stdin: ChildStdin,
    rx: Receiver<Value>,
    next_id: u32,
    docs: HashMap<String, (u32, String)>, // uri -> version and text the server has
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub fn uri(path: &Path) -> String {
    let full = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let text = full.to_string_lossy().replace('\\', "/");
    let mut out = String::from(if text.starts_with('/') { "file://" } else { "file:///" });
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || b"/-_.~:".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn read_message(r: &mut impl BufRead) -> Option<Value> {
    let mut len = 0;
    loop {
        let mut line = String::new();
        if r.read_line(&mut line).ok()? == 0 {
            return None;
        }
        if line.trim().is_empty() {
            break;
        }
        if let Some(n) = line.strip_prefix("Content-Length:") {
            len = n.trim().parse().ok()?;
        }
    }
    let mut body = vec![0; len];
    r.read_exact(&mut body).ok()?;
    json::parse(std::str::from_utf8(&body).ok()?)
}

impl Client {
    fn start(program: &str, root: &Path) -> Option<Client> {
        let mut child = Command::new(program)
            .current_dir(root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let stdin = child.stdin.take()?;
        let mut out = BufReader::new(child.stdout.take()?);
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            while let Some(v) = read_message(&mut out) {
                // Notifications (no id) are not used.
                if v.get("id").is_some() && tx.send(v).is_err() {
                    break;
                }
            }
        });
        let mut c = Client { child, stdin, rx, next_id: 1, docs: HashMap::new() };
        let params = format!(
            r#"{{"processId":{},"rootUri":{},"capabilities":{{"textDocument":{{"completion":{{"completionItem":{{"snippetSupport":false}}}}}}}}}}"#,
            std::process::id(),
            quote(&uri(root))
        );
        c.request("initialize", &params, Duration::from_secs(10))?;
        c.send(r#"{"jsonrpc":"2.0","method":"initialized","params":{}}"#).ok()?;
        Some(c)
    }

    fn send(&mut self, body: &str) -> io::Result<()> {
        write!(self.stdin, "Content-Length: {}\r\n\r\n{body}", body.len())?;
        self.stdin.flush()
    }

    /// Returns the whole reply, or None on timeout or if the server has gone.
    fn request(&mut self, method: &str, params: &str, wait: Duration) -> Option<Value> {
        let id = self.next_id;
        self.next_id += 1;
        self.send(&format!(r#"{{"jsonrpc":"2.0","id":{id},"method":"{method}","params":{params}}}"#)).ok()?;
        let end = Instant::now() + wait;
        loop {
            let msg = self.rx.recv_timeout(end.saturating_duration_since(Instant::now())).ok()?;
            if msg.get("method").is_some() {
                self.answer(&msg).ok()?;
            } else if msg.get("id") == Some(&Value::Num(id as f64)) {
                return Some(msg);
            }
        }
    }

    /// The server sometimes asks us things; give an empty answer.
    fn answer(&mut self, msg: &Value) -> io::Result<()> {
        let id = match msg.get("id") {
            Some(Value::Num(n)) => n.to_string(),
            Some(Value::Str(s)) => quote(s),
            _ => return Ok(()),
        };
        let items = msg.get("params").and_then(|p| p.get("items")).and_then(Value::arr);
        let result = match items {
            Some(a) => format!("[{}]", vec!["null"; a.len()].join(",")),
            None => "null".into(),
        };
        self.send(&format!(r#"{{"jsonrpc":"2.0","id":{id},"result":{result}}}"#))
    }

    fn sync(&mut self, path: &Path, lang: Lang, text: String) -> io::Result<()> {
        let u = uri(path);
        let msg = match self.docs.get(&u) {
            Some((_, old)) if *old == text => return Ok(()),
            Some((v, _)) => format!(
                r#"{{"jsonrpc":"2.0","method":"textDocument/didChange","params":{{"textDocument":{{"uri":{},"version":{}}},"contentChanges":[{{"text":{}}}]}}}}"#,
                quote(&u),
                v + 1,
                quote(&text)
            ),
            None => format!(
                r#"{{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{{"textDocument":{{"uri":{},"languageId":"{}","version":1,"text":{}}}}}}}"#,
                quote(&u),
                if lang == Lang::Rust { "rust" } else { "c" },
                quote(&text)
            ),
        };
        self.send(&msg)?;
        let version = self.docs.get(&u).map_or(1, |d| d.0 + 1);
        self.docs.insert(u, (version, text));
        Ok(())
    }
}

/// One server per language and project folder. None = it could not be started.
#[derive(Default)]
pub struct Servers(HashMap<(&'static str, PathBuf), Option<Client>>);

fn key(lang: Lang, path: &Path) -> Option<(&'static str, PathBuf)> {
    let program = match lang {
        Lang::Rust => "rust-analyzer",
        Lang::C => "clangd",
        Lang::Plain => return None,
    };
    let full = std::path::absolute(path).ok()?;
    let project = full.ancestors().skip(1).find(|d| d.join("Cargo.toml").exists() && lang == Lang::Rust);
    Some((program, project.or_else(|| full.parent())?.to_path_buf()))
}

impl Servers {
    fn client(&mut self, lang: Lang, path: &Path) -> Option<&mut Client> {
        let k = key(lang, path)?;
        self.0.entry(k).or_insert_with_key(|(program, root)| Client::start(program, root)).as_mut()
    }

    /// Give the server the current text (starting it if needed).
    pub fn sync(&mut self, lang: Lang, path: &Path, text: String) {
        if let Some(c) = self.client(lang, path) {
            let _ = c.sync(path, lang, text);
        }
    }

    /// `col` is counted in UTF-16 units, as the protocol requires.
    /// Err holds a note for the user about why there is no answer.
    pub fn complete(&mut self, lang: Lang, path: &Path, line: usize, col: usize) -> Result<Vec<Item>, String> {
        let name = key(lang, path).ok_or("No language server for this file type")?.0;
        let c = self.client(lang, path).ok_or(format!("{name} is not available"))?;
        let params = format!(
            r#"{{"textDocument":{{"uri":{}}},"position":{{"line":{line},"character":{col}}}}}"#,
            quote(&uri(path))
        );
        let reply = c
            .request("textDocument/completion", &params, Duration::from_secs(3))
            .ok_or(format!("{name} did not answer"))?;
        let result = reply.get("result").ok_or(format!("{name} is busy, try again"))?;
        let list = result.arr().or_else(|| result.get("items").and_then(Value::arr)).unwrap_or(&[]);
        let mut items: Vec<(&str, Item)> = list
            .iter()
            .filter_map(|v| {
                let text = |k| v.get(k).and_then(Value::str);
                let label = text("label")?.trim();
                let edit = v.get("textEdit").and_then(|e| e.get("newText")).and_then(Value::str);
                let insert = edit.or(text("insertText")).unwrap_or(label).to_string();
                let filter = text("filterText").unwrap_or(label).to_string();
                Some((text("sortText").unwrap_or(label), Item { label: label.to_string(), insert, filter }))
            })
            .collect();
        items.sort_by(|a, b| a.0.cmp(b.0));
        Ok(items.into_iter().map(|i| i.1).collect())
    }
}
