use std::time::Duration;

use base64::Engine;
use serde::Deserialize;
use serde_json::{Value, json};
use thelemail_trust::Family;
use tokio::sync::watch;
use zeroize::Zeroizing;

use crate::api::{ApiError, ErrorCode};

const ALGORITHM: &str = "PBKDF2/SHA-256";
const SOLVE_TIMEOUT: Duration = Duration::from_secs(180);
const MAX_WORKERS: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ProofError {
    #[error("proof could not be solved")]
    Failed,
    #[error("proof cancelled")]
    Cancelled,
}

#[derive(Deserialize)]
struct Challenge {
    parameters: Value,
    signature: Value,
}

pub fn is_restartable(err: &ApiError) -> bool {
    err.status() == Some(422)
        && matches!(
            err.code(),
            Some(ErrorCode::ProofRequired | ErrorCode::ProofExpired)
        )
}

fn job_id() -> String {
    hex::encode(rand::random::<[u8; 16]>())
}

fn workers() -> usize {
    std::thread::available_parallelism()
        .map(usize::from)
        .unwrap_or(1)
        .clamp(1, MAX_WORKERS)
}

fn challenge_of(raw: &Value) -> Result<Challenge, ProofError> {
    let challenge: Challenge =
        serde_json::from_value(raw.clone()).map_err(|_| ProofError::Failed)?;
    if challenge
        .parameters
        .get("algorithm")
        .and_then(Value::as_str)
        != Some(ALGORITHM)
    {
        return Err(ProofError::Failed);
    }
    Ok(challenge)
}

fn encode(challenge: &Challenge, solution: &Value) -> Zeroizing<String> {
    let payload = json!({
        "challenge": { "parameters": challenge.parameters, "signature": challenge.signature },
        "solution": solution,
    });
    Zeroizing::new(base64::engine::general_purpose::STANDARD.encode(payload.to_string()))
}

fn cancel(id: &str) {
    let _ = thelemail_trust::call::<thelemail_trust::Empty>(
        Family::Proof,
        &json!({ "op": "cancel", "id": id }),
    );
}

async fn cancelled_signal(cancelled: &mut watch::Receiver<bool>) {
    if cancelled.wait_for(|c| *c).await.is_err() {
        std::future::pending::<()>().await;
    }
}

pub async fn solve(
    raw: &Value,
    mut cancelled: watch::Receiver<bool>,
) -> Result<Zeroizing<String>, ProofError> {
    let challenge = challenge_of(raw)?;
    let id = job_id();
    let request = json!({
        "op": "solve",
        "id": id,
        "challenge": raw,
        "workers": workers(),
    });
    let mut job = tokio::task::spawn_blocking(move || {
        thelemail_trust::call::<Value>(Family::Proof, &request)
    });
    let stop = |id: &str| {
        let id = id.to_owned();
        tokio::task::spawn_blocking(move || cancel(&id));
    };
    if *cancelled.borrow() {
        stop(&id);
        return Err(ProofError::Cancelled);
    }
    let outcome = tokio::select! {
        done = &mut job => done,
        () = tokio::time::sleep(SOLVE_TIMEOUT) => {
            stop(&id);
            return Err(ProofError::Failed);
        }
        () = cancelled_signal(&mut cancelled) => {
            stop(&id);
            return Err(ProofError::Cancelled);
        }
    };
    match outcome {
        Ok(Ok(solution)) if !solution.is_null() => Ok(encode(&challenge, &solution)),
        _ => Err(ProofError::Failed),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vector() -> Value {
        json!({
            "parameters": {
                "algorithm": "PBKDF2/SHA-256",
                "nonce": "515273eca48095b0c64945aa",
                "salt": "7eb2b73ed6f1b0fedc2049e0",
                "cost": 100,
                "keyLength": 32,
                "keyPrefix": "00",
                "expiresAt": 4102444800u64,
                "data": { "p": "login" }
            },
            "signature": "b54f4015c02f1b10db2224685389853fc691a066a6b26f8f596ea1b1eccff8fe"
        })
    }

    fn decode(payload: &str) -> Value {
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(payload)
            .unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }

    #[tokio::test]
    async fn a_solved_proof_wraps_the_challenge_and_solution() {
        let (_tx, rx) = watch::channel(false);
        let payload = solve(&vector(), rx).await.expect("solved");
        let decoded = decode(&payload);
        assert_eq!(decoded["challenge"]["parameters"], vector()["parameters"]);
        assert_eq!(decoded["challenge"]["signature"], vector()["signature"]);
        assert!(decoded["solution"]["counter"].is_u64());
        assert!(
            decoded["solution"]["derivedKey"]
                .as_str()
                .unwrap()
                .starts_with("00")
        );
    }

    #[tokio::test]
    async fn a_dropped_cancel_handle_does_not_cancel() {
        let (tx, rx) = watch::channel(false);
        drop(tx);
        assert!(solve(&vector(), rx).await.is_ok());
    }

    #[tokio::test]
    async fn another_algorithm_is_refused_before_solving() {
        let (_tx, rx) = watch::channel(false);
        let mut challenge = vector();
        challenge["parameters"]["algorithm"] = json!("SHA-256");
        assert_eq!(solve(&challenge, rx).await, Err(ProofError::Failed));
    }

    #[tokio::test]
    async fn a_cancelled_proof_stops() {
        let (_tx, rx) = watch::channel(true);
        assert_eq!(solve(&vector(), rx).await, Err(ProofError::Cancelled));
    }

    #[test]
    fn only_required_and_expired_restart_a_login() {
        let body = |code: &str| format!(r#"{{"error":{{"code":"{code}","message":""}}}}"#);
        let restart = |status, code: &str| {
            is_restartable(&ApiError::from_status(
                status,
                None,
                Some(body(code).as_bytes()),
            ))
        };
        assert!(restart(422, "proof_required"));
        assert!(restart(422, "proof_expired"));
        assert!(!restart(422, "proof_invalid"));
        assert!(!restart(400, "proof_required"));
    }
}
