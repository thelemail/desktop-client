use std::collections::HashMap;

use serde_json::Value;
use thelemail_trust::tlog::{Op, Request, Response, State, run};

fn vectors() -> Value {
    let out = std::process::Command::new(std::env::var("GO").unwrap_or_else(|_| "go".into()))
        .current_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../../trust"))
        .args(["list", "-m", "-f", "{{.Dir}}", "github.com/thelemail/trust"])
        .output()
        .expect("go list");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let dir = String::from_utf8(out.stdout).expect("utf-8");
    let path = std::path::Path::new(dir.trim()).join("interop/vectors/tlog-index.json");
    serde_json::from_slice(&std::fs::read(path).expect("vectors")).expect("json")
}

fn text(step: &Value, field: &str) -> Option<String> {
    step[field].as_str().map(str::to_owned)
}

struct Rig {
    path: std::path::PathBuf,
    policy: Value,
    signing_key: String,
    accepted: Option<State>,
}

impl Rig {
    fn request(&self, op: Op, step: &Value) -> Request {
        Request {
            op,
            path: self.path.to_string_lossy().into_owned(),
            now_unix: step["nowUnix"].as_i64().unwrap_or_default(),
            policy: Some(self.policy.clone()),
            signing_key: Some(self.signing_key.clone()),
            checkpoint: text(step, "checkpoint"),
            label: text(step, "label"),
            tlog_proof: text(step, "tlogProof"),
            vrf_proof: text(step, "vrfProof"),
            statement: text(step, "statement"),
            records: step["records"].as_array().cloned().unwrap_or_default(),
            ..Request::default()
        }
    }

    fn call(&self, op: Op, step: &Value) -> Response {
        run(&self.request(op, step)).expect("tlog")
    }

    fn sync(&mut self, step: &Value, tiles: &HashMap<String, String>) -> Response {
        let previous = serde_json::from_value::<Option<State>>(step["previous"].clone())
            .expect("previous")
            .or(self.accepted.clone());
        let plan = run(&Request {
            previous,
            ..self.request(Op::Plan, step)
        })
        .expect("plan");
        if !plan.ok() {
            return plan;
        }
        let mut bundles = Vec::new();
        for tile in &plan.tiles {
            let found = tiles
                .get(&tile.path)
                .or_else(|| tile.full_path.as_ref().and_then(|p| tiles.get(p)));
            match found {
                Some(data) => bundles.push(data.clone()),
                None => return Response::unavailable("missing tile"),
            }
        }
        let applied = run(&Request {
            bundles,
            ..self.request(Op::Apply, step)
        })
        .expect("apply");
        if applied.ok() {
            self.accepted = applied.state.clone();
        }
        applied
    }
}

#[test]
fn every_shared_verdict_holds_through_the_native_interface() {
    let file = vectors();
    let cases = file["cases"].as_array().expect("cases");
    assert!(cases.len() >= 60, "{}", cases.len());
    let policy = |name: &Value| file["policies"][name.as_str().unwrap_or("current")].clone();
    for case in cases {
        let name = case["name"].as_str().unwrap();
        let dir = tempfile::tempdir().expect("tempdir");
        let mut rig = Rig {
            path: dir.path().join("index"),
            policy: policy(&case["policy"]),
            signing_key: file["directorySigningKey"].as_str().unwrap().to_owned(),
            accepted: None,
        };
        let opened = rig.call(Op::Open, &Value::Null);
        assert!(opened.ok(), "{name}: {opened:?}");
        for (at, step) in case["steps"].as_array().unwrap().iter().enumerate() {
            let out = match step["op"].as_str().unwrap() {
                "sync" => {
                    let tiles = serde_json::from_value(
                        file["tiles"][step["tiles"].as_str().unwrap_or_default()].clone(),
                    )
                    .unwrap_or_default();
                    let out = rig.sync(step, &tiles);
                    if out.ok() {
                        let state = out.state.as_ref().expect("state");
                        assert_eq!(step["treeSize"], state.tree_size, "{name}/{at}");
                    }
                    out
                }
                "check" => {
                    let out = rig.call(Op::Check, step);
                    let flag = |f: &str| step[f].as_bool().unwrap_or_default();
                    assert_eq!(out.records_needed, flag("recordsNeeded"), "{name}/{at}");
                    assert_eq!(out.trust_reset, flag("trustReset"), "{name}/{at}");
                    out
                }
                "absent" => rig.call(Op::Absent, step),
                "reopen" => {
                    if step["policy"].is_string() {
                        rig.policy = policy(&step["policy"]);
                    }
                    let out = rig.call(Op::Open, step);
                    assert!(out.ok(), "{name}/{at}: {out:?}");
                    continue;
                }
                "corrupt" => {
                    let mut raw = std::fs::read(&rig.path).expect("index");
                    let middle = raw.len() / 2;
                    raw[middle] ^= 1;
                    std::fs::write(&rig.path, raw).expect("index");
                    continue;
                }
                other => panic!("{name}/{at}: unknown op {other}"),
            };
            let got = if out.ok() { "ok" } else { out.code.as_str() };
            assert_eq!(got, step["expect"], "{name}/{at}: {out:?}");
        }
    }
}
