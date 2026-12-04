//! Finding agent endpoints (spec 18.7) and talking to them: one request, then its answer.
//!
//! Only addresses discovery found are opened, every exchange has a deadline, and an
//! endpoint's text is capped: a stuck or hostile endpoint cannot hang the server or make it
//! open arbitrary files.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::sync::mpsc;
use std::time::Duration;

use serde_json::{Value, json};

/// How long one request may take before the connection is given up.
const DEADLINE: Duration = Duration::from_secs(5);
/// The longest line read from an endpoint (the core sends at most what fits its frames).
const MAX_LINE: u64 = 16 << 20;

/// A connection to one endpoint.
struct Connection {
    writer: Box<dyn Write + Send>,
    reader: Box<dyn BufRead + Send>,
}

/// Open connections by address, and the request counter.
#[derive(Default)]
pub(crate) struct Endpoints {
    open: HashMap<String, Connection>,
    next: u64,
}

/// The addresses of the agent endpoints of this user's running apps.
fn discover() -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    #[cfg(target_os = "windows")]
    if let Ok(entries) = std::fs::read_dir(r"\\.\pipe\") {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with("strata-") {
                found.push(format!(r"\\.\pipe\{name}"));
            }
        }
    }
    #[cfg(unix)]
    {
        let base = if cfg!(target_os = "macos") {
            std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join("Library/Caches"))
        } else {
            std::env::var_os("XDG_RUNTIME_DIR").map(std::path::PathBuf::from)
        };
        if let Some(Ok(entries)) = base.map(|b| std::fs::read_dir(b.join("strata"))) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().is_some_and(|e| e == "sock") {
                    found.push(path.to_string_lossy().into_owned());
                }
            }
        }
    }
    found.sort();
    found
}

fn connect(address: &str) -> Result<Connection, String> {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // SECURITY_IDENTIFICATION: a pipe server learns who connects but cannot act as the
        // user (std adds SECURITY_SQOS_PRESENT)
        const SECURITY_IDENTIFICATION: u32 = 1 << 16;
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .security_qos_flags(SECURITY_IDENTIFICATION)
            .open(address)
            .map_err(|e| format!("cannot open {address}: {e}"))?;
        let reader = file
            .try_clone()
            .map_err(|e| format!("cannot use {address}: {e}"))?;
        Ok(Connection {
            writer: Box::new(file),
            reader: Box::new(BufReader::new(reader)),
        })
    }
    #[cfg(unix)]
    {
        let stream = std::os::unix::net::UnixStream::connect(address)
            .map_err(|e| format!("cannot connect to {address}: {e}"))?;
        let reader = stream
            .try_clone()
            .map_err(|e| format!("cannot use {address}: {e}"))?;
        Ok(Connection {
            writer: Box::new(stream),
            reader: Box::new(BufReader::new(reader)),
        })
    }
    #[cfg(not(any(unix, target_os = "windows")))]
    {
        Err(format!("no agent endpoints on this platform ({address})"))
    }
}

impl Endpoints {
    /// One request on `address`, which must be a discovered endpoint.
    fn request(&mut self, address: &str, method: &str, params: &Value) -> Result<Value, String> {
        if !self.open.contains_key(address) {
            // never a path a client made up: only endpoints discovery found are opened
            if !discover().iter().any(|a| a == address) {
                return Err(format!(
                    "{address} is no running Strata app (see list_apps)"
                ));
            }
            let connection = connect(address)?;
            self.open.insert(address.to_owned(), connection);
        }
        self.next += 1;
        let id = self.next;
        let line = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
        let Some(connection) = self.open.remove(address) else {
            return Err("connection lost".to_owned());
        };
        // the exchange runs on its own thread, so a stuck endpoint costs a deadline, not the
        // server; the connection comes back only when the exchange finished in time
        let (tx, rx) = mpsc::channel();
        let text = line.to_string();
        std::thread::spawn(move || {
            let mut connection = connection;
            let result = exchange(&mut connection, &text, id);
            let _ = tx.send((connection, result));
        });
        match rx.recv_timeout(DEADLINE) {
            Ok((connection, result)) => {
                if result.is_ok() {
                    self.open.insert(address.to_owned(), connection);
                }
                result
            }
            Err(_) => Err(format!(
                "{address} did not answer within {} s",
                DEADLINE.as_secs()
            )),
        }
    }

    /// `strata.hello` of every endpoint, with the error of those that do not answer.
    pub(crate) fn list(&mut self) -> Vec<Value> {
        discover()
            .into_iter()
            .map(|address| {
                let hello = self.request(
                    &address,
                    "strata.hello",
                    &json!({ "client": "strata-mcp", "version": env!("CARGO_PKG_VERSION") }),
                );
                let mut info = match hello {
                    Ok(mut answer) => match answer.get_mut("result").map(Value::take) {
                        Some(result) => result,
                        None => json!({ "error": answer.get("error").cloned() }),
                    },
                    Err(error) => json!({ "error": error }),
                };
                if let Some(object) = info.as_object_mut() {
                    object.insert("app".into(), Value::String(address));
                }
                info
            })
            .collect()
    }

    /// Calls `method` on `app`, or on the only running app.
    pub(crate) fn call(
        &mut self,
        app: Option<&str>,
        method: &str,
        params: &Value,
    ) -> Result<Value, String> {
        let address = if let Some(app) = app {
            app.to_owned()
        } else {
            let mut all = discover();
            if all.len() > 1 {
                return Err("several Strata apps run; pass `app` from list_apps".to_owned());
            }
            all.pop()
                .ok_or_else(|| "no Strata app with an agent endpoint runs".to_owned())?
        };
        self.request(&address, method, params)
    }
}

/// Sends one request and reads lines until its answer; notifications in between are skipped.
fn exchange(connection: &mut Connection, line: &str, id: u64) -> Result<Value, String> {
    connection
        .writer
        .write_all(format!("{line}\n").as_bytes())
        .and_then(|()| connection.writer.flush())
        .map_err(|e| format!("cannot send: {e}"))?;
    loop {
        let mut answer = String::new();
        let read = connection
            .reader
            .by_ref()
            .take(MAX_LINE)
            .read_line(&mut answer)
            .map_err(|e| format!("cannot read: {e}"))?;
        if read == 0 {
            return Err("the app closed the connection".to_owned());
        }
        if !answer.ends_with('\n') {
            return Err("the app sent a line over the limit".to_owned());
        }
        let value: Value = serde_json::from_str(&answer).map_err(|e| e.to_string())?;
        if value.get("id").and_then(Value::as_u64) == Some(id) {
            return Ok(value);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Endpoints;
    use serde_json::json;

    #[test]
    fn only_discovered_endpoints_are_opened() {
        let mut endpoints = Endpoints::default();
        let file = std::env::temp_dir().join("strata-mcp-not-an-endpoint.txt");
        let _ = std::fs::write(&file, b"keep me");
        let result = endpoints.call(Some(&file.to_string_lossy()), "tree.get", &json!({}));
        assert!(result.is_err());
        // the file was not opened for writing
        assert_eq!(std::fs::read(&file).unwrap_or_default(), b"keep me");
        let _ = std::fs::remove_file(file);
    }
}
