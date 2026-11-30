use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::{Mutex, OnceLock};

use serde_json::Value;

fn server_binary() -> &'static PathBuf {
    static BINARY: OnceLock<PathBuf> = OnceLock::new();
    BINARY.get_or_init(|| {
        let out =
            std::env::temp_dir().join(format!("thelemail-opaque-server-{}", std::process::id()));
        let status = Command::new(std::env::var("GO").unwrap_or_else(|_| "go".into()))
            .current_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../../xtask/go"))
            .env("GOWORK", "off")
            .args(["build", "-o"])
            .arg(&out)
            .arg("./opaque-server")
            .status()
            .expect("go build opaque-server");
        assert!(status.success(), "go build opaque-server failed");
        out
    })
}

struct Process {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

pub(crate) struct Server(Mutex<Process>);

impl Server {
    pub(crate) fn start() -> Self {
        let mut child = Command::new(server_binary())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("spawn opaque-server");
        let stdin = child.stdin.take().unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        Self(Mutex::new(Process {
            child,
            stdin,
            stdout,
        }))
    }

    pub(crate) fn ask(&self, request: Value) -> String {
        let mut process = self.0.lock().unwrap();
        writeln!(process.stdin, "{request}").unwrap();
        let mut line = String::new();
        process.stdout.read_line(&mut line).unwrap();
        let reply: Value = serde_json::from_str(&line).unwrap();
        assert!(reply["error"].is_null(), "opaque-server {request}: {reply}");
        reply["message"].as_str().unwrap().to_owned()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        if let Ok(mut process) = self.0.lock() {
            let _ = process.child.kill();
            let _ = process.child.wait();
        }
    }
}
