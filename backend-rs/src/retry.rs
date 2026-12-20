//! Shared retry policy for flaky network calls.
//!
//! Only likely-transient failures are retried: timeouts, dropped connections,
//! HTTP 5xx and YouTube's intermittent checks. Backoff is short, so a real
//! failure still fails quickly instead of hanging the UI.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// Total attempts for metadata, cover art and search requests.
pub const ATTEMPTS: usize = 3;

/// Base delay before the first retry; each further retry doubles it.
const BASE_DELAY: Duration = Duration::from_millis(500);
const MAX_DELAY: Duration = Duration::from_secs(4);

/// Backoff after a failed attempt (1-based): 500ms, 1s, 2s, ...
pub fn backoff(attempt: usize) -> Duration {
    let exponent = attempt.saturating_sub(1).min(8) as u32;
    (BASE_DELAY * 2u32.saturating_pow(exponent)).min(MAX_DELAY)
}

/// YouTube's bot check arrives as a long paragraph of links; callers show
/// this shorter line instead.
pub fn is_bot_check(message: &str) -> bool {
    message.to_ascii_lowercase().contains("sign in to confirm")
}

/// Whether an error message from HTTP or `yt-dlp` looks worth retrying.
pub fn is_transient(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    [
        "timed out",
        "timeout",
        "too long",
        "temporarily",
        "connection",
        "network",
        "reset by peer",
        "broken pipe",
        "dns",
        "no such host",
        "try again",
        "stalled",
        "http error 5",
        "http error 408",
        "http error 429",
        "too many requests",
        "rate limit",
        "sign in to confirm",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

/// Wait `delay`, checking for cancellation every 100ms so `cancel` is not
/// stuck behind a whole backoff. Returns `false` if cancelled while waiting.
pub async fn pause(delay: Duration, cancel: Option<&AtomicBool>) -> bool {
    let mut remaining = delay;
    let slice = Duration::from_millis(100);
    loop {
        if cancel.is_some_and(|flag| flag.load(Ordering::SeqCst)) {
            return false;
        }
        if remaining.is_zero() {
            return true;
        }
        let step = remaining.min(slice);
        tokio::time::sleep(step).await;
        remaining = remaining.saturating_sub(step);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backs_off_exponentially_and_caps() {
        assert_eq!(backoff(1), Duration::from_millis(500));
        assert_eq!(backoff(2), Duration::from_secs(1));
        assert_eq!(backoff(3), Duration::from_secs(2));
        assert_eq!(backoff(4), Duration::from_secs(4));
        assert_eq!(backoff(20), Duration::from_secs(4));
    }

    #[test]
    fn spots_transient_errors() {
        assert!(is_transient(
            "YouTube took too long to answer. Please try again."
        ));
        assert!(is_transient(
            "error sending request for url: operation timed out"
        ));
        assert!(is_transient("Sign in to confirm you're not a bot"));
        assert!(is_transient("HTTP Error 503: Service Unavailable"));
        assert!(is_transient(
            "The download stalled or timed out. Please try again."
        ));
    }

    #[test]
    fn ignores_permanent_errors() {
        assert!(!is_transient("Video unavailable"));
        assert!(!is_transient(
            "Could not start yt-dlp: The system cannot find the file specified."
        ));
        assert!(!is_transient("Private video"));
    }

    #[tokio::test]
    async fn pause_stops_early_on_cancel() {
        let cancel = AtomicBool::new(true);
        assert!(!pause(Duration::from_secs(5), Some(&cancel)).await);

        let open = AtomicBool::new(false);
        assert!(pause(Duration::from_millis(10), Some(&open)).await);
    }
}
