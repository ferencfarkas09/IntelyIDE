//! The only place a delivery gesture is made. A delivery leaves a loop only after a person's own click, so the token that
//! proves the click can be made here and nowhere else.
//!
//! * The function that makes a token exists only with the cargo feature `ui-gate`. Only the Tauri app's UI module turns that
//!   feature on (`src-tauri/src/modules/loops.rs` answers the button press); this crate's own tests turn it on for
//!   themselves. A crate that depends on `intely-loops` without the feature cannot make a token at all, and
//!   `tests/guards.rs` fails the build if any other manifest asks for the feature or any other file names the function.
//! * The token cannot be copied, cannot be deserialised and is consumed by value.
//! * It is only an invitation to start: `Engine::authorize_deliver` checks it (bound to the pending request and its content
//!   hash, valid for 60 seconds from the click), spends it and saves a "delivering" mark BEFORE the IDE does anything. The
//!   result is a [`DeliverPermit`], which has no time limit, so a slow push cannot expire half way.

#[cfg(feature = "ui-gate")]
use std::sync::atomic::{AtomicU64, Ordering};

#[cfg(feature = "ui-gate")]
use crate::engine::Clock;
#[cfg(feature = "ui-gate")]
use crate::state::DeliverRequest;
#[cfg(feature = "ui-gate")]
use crate::store::sha256_hex;

#[cfg(feature = "ui-gate")]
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

/// Permission to carry out one delivery, issued by `Engine::authorize_deliver` after it spent the token and saved the
/// "delivering" mark. It lives in memory only: after a restart a delivery that was under way needs the person's explicit
/// decision (`Engine::resolve_interrupted_delivery`), never an automatic retry. Not `Clone`, not serialisable.
#[derive(Debug)]
pub struct DeliverPermit {
    run_id: String,
    request_id: String,
    /// The nonce of the gesture this permit was issued for. A permit completes only the authorisation that spent THIS
    /// nonce, so a permit from before `resolve_interrupted_delivery(NotDelivered)` cannot complete a reopened one.
    nonce: String,
}

impl DeliverPermit {
    pub(crate) fn new(run_id: String, request_id: String, nonce: String) -> Self {
        DeliverPermit {
            run_id,
            request_id,
            nonce,
        }
    }
    pub fn nonce(&self) -> &str {
        &self.nonce
    }
    pub fn run_id(&self) -> &str {
        &self.run_id
    }
    pub fn request_id(&self) -> &str {
        &self.request_id
    }
}

/// Call this from the handler of the person's click on "Deliver" (and only there), with the request the person was shown.
#[cfg(feature = "ui-gate")]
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
