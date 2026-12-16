//! Connection-level backpressure and liveness policy for `qidi agent serve`.
//!
//! T2a added authentication, origin gating and a connection cap. This module adds
//! the per-connection health policy on top of it:
//!
//! * defaults for the bounded WS↔agent queues and for the write timeout;
//! * [`BackpressurePolicy`] — validates operator-supplied values, falling back to
//!   the defaults when a value is `0` (a capacity-0 channel would reject every
//!   send and a zero timeout would evict every client immediately);
//! * [`PongWatchdog`] — tracks the last WebSocket `Pong` per connection and
//!   decides whether a peer has gone silent (a dead peer that never closes the
//!   TCP socket keeps the read task and the queues alive otherwise).
//!
//! The module is deliberately free of axum/tokio runtime state so every policy
//! can be exercised by plain unit tests.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tracing::warn;

/// Default depth of the bounded WS↔agent queues.
pub const DEFAULT_CHANNEL_CAPACITY: usize = 256;

/// Default timeout for a single queue send / WebSocket write.
pub const DEFAULT_WRITE_TIMEOUT: Duration = Duration::from_secs(10);

/// Default pong deadline; spans at least three 15s keepalive periods.
pub const DEFAULT_PONG_TIMEOUT: Duration = Duration::from_secs(45);

/// [`DEFAULT_WRITE_TIMEOUT`] expressed in whole seconds.
///
/// CLIs that expose the timeout as a `u64` of seconds (and whose argument
/// defaults must be `const` expressions) derive from this instead of
/// duplicating the magic number.
pub const DEFAULT_WRITE_TIMEOUT_SECS: u64 = DEFAULT_WRITE_TIMEOUT.as_secs();

/// [`DEFAULT_PONG_TIMEOUT`] expressed in whole seconds.
///
/// See [`DEFAULT_WRITE_TIMEOUT_SECS`] for why this exists.
pub const DEFAULT_PONG_TIMEOUT_SECS: u64 = DEFAULT_PONG_TIMEOUT.as_secs();

/// Validated connection-level policy handed to every connection task.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BackpressurePolicy {
    /// Capacity of the bounded WS↔agent channels.
    pub channel_capacity: usize,
    /// Timeout applied to queue sends and WebSocket writes.
    pub write_timeout: Duration,
    /// Maximum time without a `Pong` before the connection is considered dead.
    pub pong_timeout: Duration,
}

impl Default for BackpressurePolicy {
    fn default() -> Self {
        Self {
            channel_capacity: DEFAULT_CHANNEL_CAPACITY,
            write_timeout: DEFAULT_WRITE_TIMEOUT,
            pong_timeout: DEFAULT_PONG_TIMEOUT,
        }
    }
}

impl BackpressurePolicy {
    /// Apply operator-supplied values, replacing invalid (`0`) ones with the
    /// defaults and warning once per invalid value.
    pub fn sanitize(
        channel_capacity: usize,
        write_timeout: Duration,
        pong_timeout: Duration,
    ) -> Self {
        let channel_capacity = if channel_capacity == 0 {
            warn!(
                "channel_capacity=0 is invalid; falling back to {}",
                DEFAULT_CHANNEL_CAPACITY
            );
            DEFAULT_CHANNEL_CAPACITY
        } else {
            channel_capacity
        };

        Self {
            channel_capacity,
            write_timeout: sanitize_duration("write_timeout", write_timeout, DEFAULT_WRITE_TIMEOUT),
            pong_timeout: sanitize_duration("pong_timeout", pong_timeout, DEFAULT_PONG_TIMEOUT),
        }
    }
}

/// Replace a zero duration with `default`, warning about the invalid value.
fn sanitize_duration(name: &str, value: Duration, default: Duration) -> Duration {
    if value.is_zero() {
        warn!("{name}=0 is invalid; falling back to {default:?}");
        default
    } else {
        value
    }
}

/// Liveness tracker for one WebSocket connection.
///
/// The watchdog is cheap to clone (the timestamp lives behind an [`Arc`]) so the
/// read task can record pongs while the write task polls for timeouts.
///
/// A connection is considered dead once **no** pong has arrived for the whole
/// [`PongWatchdog::timeout`] window; an elapsed time exactly equal to the
/// timeout already counts as timed out.
#[derive(Debug, Clone)]
pub struct PongWatchdog {
    timeout: Duration,
    last_pong_ms: Arc<AtomicU64>,
}

impl PongWatchdog {
    /// Create a watchdog whose clock starts now, so a fresh connection is never
    /// immediately timed out.
    pub fn new(timeout: Duration) -> Self {
        Self {
            timeout,
            last_pong_ms: Arc::new(AtomicU64::new(now_ms_u64())),
        }
    }

    /// Configured pong deadline.
    pub fn timeout(&self) -> Duration {
        self.timeout
    }

    /// Record a `Pong` observed right now.
    pub fn record_pong(&self) {
        self.record_pong_at(now_ms());
    }

    /// [`Self::record_pong`] with an explicit clock (test seam).
    pub fn record_pong_at(&self, now_ms: u128) {
        self.last_pong_ms
            .store(clamp_to_u64(now_ms), Ordering::Relaxed);
    }

    /// Whether the peer has been silent for at least the pong timeout.
    pub fn is_timed_out(&self) -> bool {
        self.is_timed_out_at(now_ms())
    }

    /// [`Self::is_timed_out`] with an explicit clock (test seam).
    pub fn is_timed_out_at(&self, now_ms: u128) -> bool {
        let last_pong = u128::from(self.last_pong_ms.load(Ordering::Relaxed));
        now_ms.saturating_sub(last_pong) >= self.timeout.as_millis()
    }
}

/// Current wall-clock time in milliseconds since the Unix epoch.
fn now_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis())
        .unwrap_or(0)
}

fn now_ms_u64() -> u64 {
    clamp_to_u64(now_ms())
}

/// Saturating conversion: an unreachable far-future timestamp must not wrap into
/// an "already timed out" value.
fn clamp_to_u64(ms: u128) -> u64 {
    u64::try_from(ms).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TIMEOUT_MS: u64 = 1_000;

    fn watchdog() -> PongWatchdog {
        PongWatchdog::new(Duration::from_millis(TIMEOUT_MS))
    }

    #[test]
    fn new_connection_is_not_timed_out() {
        let watchdog = PongWatchdog::new(DEFAULT_PONG_TIMEOUT);
        assert!(!watchdog.is_timed_out());
        assert_eq!(watchdog.timeout(), DEFAULT_PONG_TIMEOUT);
    }

    #[test]
    fn times_out_without_pong() {
        let watchdog = watchdog();
        watchdog.record_pong_at(10_000);
        // Just inside the window: still alive.
        assert!(!watchdog.is_timed_out_at(10_000 + TIMEOUT_MS as u128 - 1));
        // Past the window: dead.
        assert!(watchdog.is_timed_out_at(10_000 + TIMEOUT_MS as u128 + 1));
        assert!(watchdog.is_timed_out_at(60_000));
    }

    #[test]
    fn pong_resets_the_clock() {
        let watchdog = watchdog();
        watchdog.record_pong_at(10_000);
        assert!(!watchdog.is_timed_out_at(10_500));

        // A later pong moves the deadline forward.
        watchdog.record_pong_at(10_500);
        assert!(!watchdog.is_timed_out_at(11_499));
        assert!(watchdog.is_timed_out_at(11_500));
    }

    #[test]
    fn boundary_equal_to_timeout_is_timed_out() {
        let watchdog = watchdog();
        watchdog.record_pong_at(1_000);
        assert!(
            watchdog.is_timed_out_at(1_000 + u128::from(TIMEOUT_MS)),
            "elapsed == timeout must count as timed out"
        );
    }

    #[test]
    fn record_pong_uses_the_wall_clock() {
        let watchdog = PongWatchdog::new(DEFAULT_PONG_TIMEOUT);
        watchdog.record_pong();
        assert!(!watchdog.is_timed_out());
    }

    #[test]
    fn clones_share_the_timestamp() {
        let watchdog = watchdog();
        let clone = watchdog.clone();
        clone.record_pong_at(5_000);
        assert!(!watchdog.is_timed_out_at(5_500));
        watchdog.record_pong_at(9_000);
        assert!(!clone.is_timed_out_at(9_500));
    }

    #[test]
    fn sanitize_replaces_zero_values_with_defaults() {
        let policy = BackpressurePolicy::sanitize(0, Duration::ZERO, Duration::ZERO);
        assert_eq!(policy, BackpressurePolicy::default());
        assert_eq!(policy.channel_capacity, DEFAULT_CHANNEL_CAPACITY);
        assert_eq!(policy.write_timeout, DEFAULT_WRITE_TIMEOUT);
        assert_eq!(policy.pong_timeout, DEFAULT_PONG_TIMEOUT);
    }

    #[test]
    fn second_granularity_defaults_stay_in_sync() {
        // The CLI defaults are derived from these consts; a drift here would
        // silently change the operator-facing defaults.
        assert_eq!(
            DEFAULT_WRITE_TIMEOUT,
            Duration::from_secs(DEFAULT_WRITE_TIMEOUT_SECS)
        );
        assert_eq!(
            DEFAULT_PONG_TIMEOUT,
            Duration::from_secs(DEFAULT_PONG_TIMEOUT_SECS)
        );
    }

    #[test]
    fn sanitize_keeps_valid_values() {
        let policy =
            BackpressurePolicy::sanitize(1, Duration::from_secs(1), Duration::from_secs(2));
        assert_eq!(policy.channel_capacity, 1);
        assert_eq!(policy.write_timeout, Duration::from_secs(1));
        assert_eq!(policy.pong_timeout, Duration::from_secs(2));
    }
}
