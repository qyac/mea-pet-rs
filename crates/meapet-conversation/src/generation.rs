//! Unified `GenerationGuard` / `TurnToken` built on `tokio_util::sync::CancellationToken`.
//!
//! Guarantees that switching backends, reloading config, starting a new turn, or cancelling
//! immediately cancels any in-flight LLM stream, TTS synthesis, and audio/bubble queue so
//! stale results can NEVER cross-contaminate the active session (`HANDOFF.md` §5).

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use tokio_util::sync::CancellationToken;

/// Immutable handle representing one active turn generation.
#[derive(Clone, Debug)]
pub struct TurnToken {
    generation: u64,
    token: CancellationToken,
    current_generation: Arc<AtomicU64>,
}

impl TurnToken {
    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn cancellation_token(&self) -> CancellationToken {
        self.token.clone()
    }

    /// Returns `true` strictly if this token has not been cancelled AND still matches the
    /// active generation counter.
    pub fn is_active(&self) -> bool {
        !self.token.is_cancelled()
            && self.current_generation.load(Ordering::Acquire) == self.generation
    }

    pub fn is_cancelled(&self) -> bool {
        !self.is_active()
    }

    /// Cancels this turn explicitly.
    pub fn cancel(&self) {
        self.token.cancel();
    }
}

/// Manages monotonic session/turn generations with a single active `CancellationToken`.
pub struct GenerationGuard {
    current: Arc<AtomicU64>,
    active_token: Mutex<CancellationToken>,
}

impl Default for GenerationGuard {
    fn default() -> Self {
        Self::new()
    }
}

impl GenerationGuard {
    pub fn new() -> Self {
        Self {
            current: Arc::new(AtomicU64::new(0)),
            active_token: Mutex::new(CancellationToken::new()),
        }
    }

    /// Returns the latest generation number.
    pub fn current_generation(&self) -> u64 {
        self.current.load(Ordering::Acquire)
    }

    /// Cancels the previous generation (if any), advances the generation counter, and returns
    /// a fresh [`TurnToken`] for the new turn / backend lifecycle.
    pub fn begin_next(&self) -> TurnToken {
        let mut guard = self.active_token.lock().unwrap_or_else(|e| e.into_inner());
        guard.cancel();
        let next_gen = self.current.fetch_add(1, Ordering::AcqRel) + 1;
        let fresh = CancellationToken::new();
        *guard = fresh.clone();
        TurnToken {
            generation: next_gen,
            token: fresh,
            current_generation: Arc::clone(&self.current),
        }
    }

    /// Cancels whatever generation is currently active without starting a new one.
    pub fn cancel_active(&self) {
        let guard = self.active_token.lock().unwrap_or_else(|e| e.into_inner());
        guard.cancel();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn advancing_generation_invalidates_previous_turn_token() {
        let guard = GenerationGuard::new();
        let t1 = guard.begin_next();
        assert_eq!(t1.generation(), 1);
        assert!(t1.is_active());

        let t2 = guard.begin_next();
        assert_eq!(t2.generation(), 2);
        assert!(t1.is_cancelled());
        assert!(!t1.is_active());
        assert!(t2.is_active());

        guard.cancel_active();
        assert!(t2.is_cancelled());
    }
}
