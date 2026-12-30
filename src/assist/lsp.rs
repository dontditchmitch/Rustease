//! A very small Language Server Protocol client, used only for completion.

use std::collections::HashMap;
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, TryRecvError};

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
    ready: bool,         // the server has answered "initialize"
    wanted: Option<u32>, // id of the completion request we are waiting for
    docs: HashMap<String, Doc>,
}

struct Doc {
    version: u32,
    lang: Lang,
    text: String,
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
    let mut out = String::from(if text.starts_with('/') {
        "file://"
    } else {
        "file:///"
    });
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
    fn start(program: &Path, root: &Path) -> Option<Client> {
        let mut command = Command::new(program);
        // Its own process group, so Ctrl+C aimed at your program leaves it running.
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
        #[cfg(windows)]
        std::os::windows::process::CommandExt::creation_flags(&mut command, 0x200);
        let mut child = command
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
        let mut c = Client {
            child,
            stdin,
            rx,
            next_id: 1,
            ready: false,
            wanted: None,
            docs: HashMap::new(),
        };
        let params = format!(
            r#"{{"processId":{},"rootUri":{},"capabilities":{{"textDocument":{{"completion":{{"completionItem":{{"snippetSupport":false}}}}}}}}}}"#,
            std::process::id(),
            quote(&uri(root))
        );
        c.request("initialize", &params).ok()?; // answered later, in poll()
        Some(c)
    }

    fn send(&mut self, body: &str) -> io::Result<()> {
        write!(self.stdin, "Content-Length: {}\r\n\r\n{body}", body.len())?;
        self.stdin.flush()
    }

    fn request(&mut self, method: &str, params: &str) -> io::Result<u32> {
        let id = self.next_id;
        self.next_id += 1;
        self.send(&format!(
            r#"{{"jsonrpc":"2.0","id":{id},"method":"{method}","params":{params}}}"#
        ))?;
        Ok(id)
    }

    /// Deal with anything the server has sent, without waiting.
    /// Returns the reply to the latest completion request when it arrives.
    fn poll(&mut self) -> Result<Option<Value>, TryRecvError> {
        let mut answer = None;
        loop {
            let msg = match self.rx.try_recv() {
                Ok(msg) => msg,
                Err(TryRecvError::Empty) => return Ok(answer),
                Err(e) => return Err(e),
            };
            let id = match msg.get("id") {
                Some(Value::Num(n)) => Some(*n as u32),
                _ => None,
            };
            if msg.get("method").is_some() {
                let _ = self.answer(&msg);
            } else if !self.ready && id == Some(1) {
                self.ready = true;
                let _ = self.send(r#"{"jsonrpc":"2.0","method":"initialized","params":{}}"#);
                let opens: Vec<String> = self.docs.iter().map(|(u, d)| did_open(u, d)).collect();
                for open in opens {
                    let _ = self.send(&open);
                }
            } else if id.is_some() && id == self.wanted {
                self.wanted = None;
                answer = Some(msg);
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
        let items = msg
            .get("params")
            .and_then(|p| p.get("items"))
            .and_then(Value::arr);
        let result = match items {
            Some(a) => format!("[{}]", vec!["null"; a.len()].join(",")),
            None => "null".into(),
        };
        self.send(&format!(
            r#"{{"jsonrpc":"2.0","id":{id},"result":{result}}}"#
        ))
    }

    /// Remember the text, and pass it on once the server is ready.
    fn sync(&mut self, path: &Path, lang: Lang, text: String) -> io::Result<()> {
        let u = uri(path);
        match self.docs.get_mut(&u) {
            Some(doc) if doc.text == text => {}
            Some(doc) => {
                doc.version += 1;
                doc.text = text;
                if self.ready {
                    let msg = format!(
                        r#"{{"jsonrpc":"2.0","method":"textDocument/didChange","params":{{"textDocument":{{"uri":{},"version":{}}},"contentChanges":[{{"text":{}}}]}}}}"#,
                        quote(&u),
                        doc.version,
                        quote(&doc.text)
                    );
                    self.send(&msg)?;
                }
            }
            None => {
                let doc = Doc {
                    version: 1,
                    lang,
                    text,
                };
                if self.ready {
                    self.send(&did_open(&u, &doc))?;
                }
                self.docs.insert(u, doc);
            }
        }
        Ok(())
    }
}

fn did_open(uri: &str, doc: &Doc) -> String {
    format!(
        r#"{{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{{"textDocument":{{"uri":{},"languageId":"{}","version":{},"text":{}}}}}}}"#,
        quote(uri),
        if doc.lang == Lang::Rust { "rust" } else { "c" },
        doc.version,
        quote(&doc.text)
    )
}

/// The suggestions in a completion reply, best first.
fn items(reply: &Value) -> Vec<Item> {
    let Some(result) = reply.get("result") else {
        return Vec::new();
    };
    let list = result
        .arr()
        .or_else(|| result.get("items").and_then(Value::arr))
        .unwrap_or(&[]);
    let mut items: Vec<(&str, Item)> = list
        .iter()
        .filter_map(|v| {
            let text = |k| v.get(k).and_then(Value::str);
            let label = text("label")?.trim();
            let edit = v
                .get("textEdit")
                .and_then(|e| e.get("newText"))
                .and_then(Value::str);
            let insert = edit.or(text("insertText")).unwrap_or(label).to_string();
            let filter = text("filterText").unwrap_or(label).to_string();
            Some((
                text("sortText").unwrap_or(label),
                Item {
                    label: label.to_string(),
                    insert,
                    filter,
                },
            ))
        })
        .collect();
    items.sort_by(|a, b| a.0.cmp(b.0));
    items.into_iter().map(|i| i.1).collect()
}

/// One server per language and project folder. None = it could not be started.
#[derive(Default)]
pub struct Servers {
    clients: HashMap<(Lang, PathBuf), Option<Client>>,
    programs: Vec<(Lang, PathBuf)>, // where each server program was found
}

fn root(lang: Lang, path: &Path) -> Option<PathBuf> {
    let full = std::path::absolute(path).ok()?;
    let project = full
        .ancestors()
        .skip(1)
        .find(|d| d.join("Cargo.toml").exists() && lang == Lang::Rust);
    Some(project.or_else(|| full.parent())?.to_path_buf())
}

impl Servers {
    pub fn set_program(&mut self, lang: Lang, program: PathBuf) {
        self.programs.push((lang, program));
    }

    /// Stop every server; they start again when next needed.
    pub fn restart(&mut self) {
        self.clients.clear();
    }

    fn client(&mut self, lang: Lang, path: &Path) -> Option<&mut Client> {
        let program = &self.programs.iter().find(|p| p.0 == lang)?.1;
        let key = (lang, root(lang, path)?);
        self.clients
            .entry(key)
            .or_insert_with_key(|(_, root)| Client::start(program, root))
            .as_mut()
    }

    /// Give the server the current text (starting it if needed).
    pub fn sync(&mut self, lang: Lang, path: &Path, text: String) {
        if let Some(c) = self.client(lang, path) {
            let _ = c.sync(path, lang, text);
        }
    }

    /// Ask for suggestions; the answer comes from `poll`. False if the server
    /// is not running or not ready. `col` is counted in UTF-16 units.
    pub fn complete(&mut self, lang: Lang, path: &Path, line: usize, col: usize) -> bool {
        let Some(c) = self.client(lang, path).filter(|c| c.ready) else {
            return false;
        };
        let params = format!(
            r#"{{"textDocument":{{"uri":{}}},"position":{{"line":{line},"character":{col}}}}}"#,
            quote(&uri(path))
        );
        c.wanted = c.request("textDocument/completion", &params).ok();
        c.wanted.is_some()
    }

    pub fn poll(&mut self) -> Option<Vec<Item>> {
        let mut found = None;
        for slot in self.clients.values_mut() {
            let Some(c) = slot else { continue };
            match c.poll() {
                Ok(Some(reply)) => found = Some(items(&reply)),
                Ok(None) => {}
                Err(_) => *slot = None, // the server stopped
            }
        }
        found
    }
}
