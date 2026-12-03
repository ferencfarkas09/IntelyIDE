//! The only place a delivery gesture is made. A delivery leaves a loop only after a person's own click, so the token that
//! proves the click can be made here and nowhere else: the function below is named by the IDE's UI-facing commands (the
//! Tauri module that answers a button press) and by this crate's tests. The agent host, the permission broker, the MCP
//! server and the sidecar never name it, and `tests/guards.rs` fails the build if they do.
//!
//! The token cannot be copied, cannot be deserialised and is consumed by value; the engine also records its nonce, checks
//! that it is bound to the pending request and its content hash, and refuses it after 60 seconds.

use std::sync::atomic::{AtomicU64, Ordering};

use crate::engine::Clock;
use crate::state::DeliverRequest;
use crate::store::sha256_hex;

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// Proof that a person confirmed one delivery request. Not `Clone`, not `Copy`, not `Serialize`, not `Deserialize`.
#[derive(Debug)]
pub struct GestureToken {
    run_id: String,
    request_id: String,
    content_hash: String,
    nonce: String,
    minted_ms: u64,
}

impl GestureToken {
    pub(crate) fn run_id(&self) -> &str {
        &self.run_id
    }
    pub(crate) fn request_id(&self) -> &str {
        &self.request_id
    }
    pub(crate) fn content_hash(&self) -> &str {
        &self.content_hash
    }
    pub(crate) fn nonce(&self) -> &str {
        &self.nonce
    }
    pub(crate) fn minted_ms(&self) -> u64 {
        self.minted_ms
    }
}

/// Call this from the handler of the person's click on "Deliver" (and only there), with the request the person was shown.
pub fn mint_gesture_token(request: &DeliverRequest, clock: &dyn Clock) -> GestureToken {
    let now = clock.now_ms();
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    GestureToken {
        run_id: request.run_id.clone(),
        request_id: request.request_id.clone(),
        content_hash: request.content_hash.clone(),
        nonce: sha256_hex(
            format!(
                "{}|{}|{}|{}",
                request.request_id, request.content_hash, now, n
            )
            .as_bytes(),
        ),
        minted_ms: now,
    }
}
