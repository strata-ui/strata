//! Finding agent endpoints (spec 18.7) and talking to them: one request, then its answer.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};

use serde_json::{Value, json};

/// A connection to one endpoint.
struct Connection {
    writer: Box<dyn Write>,
    reader: Box<dyn BufRead>,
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
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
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
    fn request(&mut self, address: &str, method: &str, params: &Value) -> Result<Value, String> {
        if !self.open.contains_key(address) {
            let connection = connect(address)?;
            self.open.insert(address.to_owned(), connection);
        }
        self.next += 1;
        let id = self.next;
        let line = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
        let result = self
            .open
            .get_mut(address)
            .ok_or_else(|| "connection lost".to_owned())
            .and_then(|c| exchange(c, &line.to_string(), id));
        if result.is_err() {
            // a broken connection is opened again next time
            self.open.remove(address);
        }
        result
    }

    /// `strata.hello` of every endpoint that answers.
    pub(crate) fn list(&mut self) -> Vec<Value> {
        let mut apps = Vec::new();
        for address in discover() {
            if let Ok(mut hello) = self.request(
                &address,
                "strata.hello",
                &json!({ "client": "strata-mcp", "version": env!("CARGO_PKG_VERSION") }),
            ) {
                let mut info = hello.get_mut("result").map_or(Value::Null, Value::take);
                if let Some(object) = info.as_object_mut() {
                    object.insert("app".into(), Value::String(address.clone()));
                }
                apps.push(info);
            }
        }
        apps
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
            .read_line(&mut answer)
            .map_err(|e| format!("cannot read: {e}"))?;
        if read == 0 {
            return Err("the app closed the connection".to_owned());
        }
        let value: Value = serde_json::from_str(&answer).map_err(|e| e.to_string())?;
        if value.get("id").and_then(Value::as_u64) == Some(id) {
            return Ok(value);
        }
        if value.get("method").and_then(Value::as_str) == Some("strata.denied") {
            return Err(format!(
                "the app denied access: {}",
                value["params"]["reason"]
            ));
        }
    }
}
