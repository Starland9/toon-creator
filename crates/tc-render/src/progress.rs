//! Progress reporting and cancellation of a render.
//!
//! [`RenderProgress`] is what [`crate::render::render`] reports to its callback, [`CancelToken`]
//! is how a caller stops it, and [`ProgressParser`] reads the `key=value` blocks that ffmpeg
//! prints on `-progress pipe:1`.

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use tokio::sync::watch;

/// A step of a render, in the order they happen.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "phase", rename_all = "camelCase")]
pub enum RenderProgress {
    /// Segment `i` (0-based index in the timeline) of `n` is being normalized to the output
    /// format. Only reported for segments that are not already in the cache.
    Normalizing {
        /// Index of the segment in the timeline.
        i: usize,
        /// Number of segments of the timeline.
        n: usize,
    },
    /// The voices, effects, branding audio and music are being mixed.
    Mixing,
    /// The mix is being brought to the loudness target.
    Loudness,
    /// The video is being encoded (subtitles and logo burnt in) and muxed with the audio.
    Encoding {
        /// Share done, `0..=1`; never goes backwards and reaches 1 only when the encode ended.
        progress: f64,
    },
    /// The output file is complete.
    Done,
}

/// Lets a caller stop a running render. Clones share the same state: cancel any of them.
#[derive(Debug, Clone)]
pub struct CancelToken {
    state: Arc<watch::Sender<bool>>,
}

impl Default for CancelToken {
    fn default() -> Self {
        Self::new()
    }
}

impl CancelToken {
    /// A token that is not cancelled.
    #[must_use]
    pub fn new() -> Self {
        Self {
            state: Arc::new(watch::channel(false).0),
        }
    }

    /// Asks the render to stop. Idempotent.
    pub fn cancel(&self) {
        self.state.send_replace(true);
    }

    /// Whether [`cancel`](Self::cancel) was called.
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        *self.state.borrow()
    }

    /// Resolves once the token is cancelled (immediately if it already is).
    pub async fn cancelled(&self) {
        let mut rx = self.state.subscribe();
        // The sender lives in `self`, so waiting cannot fail.
        let _ = rx.wait_for(|cancelled| *cancelled).await;
    }
}

/// Reads the `-progress pipe:1` output of ffmpeg: blocks of `key=value` lines, each ending with
/// `progress=continue` (or `progress=end`).
///
/// The position never goes backwards. ffmpeg prints the position in microseconds under both
/// `out_time_us` and `out_time_ms` (the latter name is a long-standing misnomer), so both are
/// read as microseconds.
#[derive(Debug, Default)]
pub struct ProgressParser {
    position_s: Option<f64>,
}

impl ProgressParser {
    /// Feeds one line. At the end of a block, returns the position reached in the output, in
    /// seconds; `None` for every other line and for a block without a known position yet.
    pub fn feed(&mut self, line: &str) -> Option<f64> {
        let (key, value) = line.trim().split_once('=')?;
        match key {
            "out_time_us" | "out_time_ms" => {
                // `N/A` and the negative placeholders printed before the first frame are ignored.
                if let Ok(micros) = value.trim().parse::<i64>()
                    && micros >= 0
                {
                    #[allow(clippy::cast_precision_loss)]
                    let seconds = micros as f64 / 1_000_000.0;
                    self.position_s = Some(self.position_s.map_or(seconds, |p| p.max(seconds)));
                }
                None
            }
            "progress" => self.position_s,
            _ => None,
        }
    }
}

/// `position_s / total_s` clamped to `0..=1` (0 when `total_s` is not positive).
#[must_use]
pub fn fraction(position_s: f64, total_s: f64) -> f64 {
    if total_s > 0.0 && position_s.is_finite() {
        (position_s / total_s).clamp(0.0, 1.0)
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BLOCK: &str = "frame=30\nfps=0.00\nstream_0_0_q=-1.0\nbitrate=N/A\ntotal_size=N/A\n\
        out_time_us=1000000\nout_time_ms=1000000\nout_time=00:00:01.000000\ndup_frames=0\n\
        drop_frames=0\nspeed=2x\nprogress=continue\n";

    fn run(parser: &mut ProgressParser, text: &str) -> Vec<f64> {
        text.lines().filter_map(|l| parser.feed(l)).collect()
    }

    #[test]
    fn a_block_yields_its_position_once_at_the_end() {
        let mut parser = ProgressParser::default();
        assert_eq!(run(&mut parser, BLOCK), vec![1.0]);
    }

    #[test]
    fn placeholders_before_the_first_frame_give_no_position() {
        let mut parser = ProgressParser::default();
        let early = "out_time_us=N/A\nout_time_ms=-9223372036854775807\nprogress=continue\n";
        assert!(run(&mut parser, early).is_empty());
    }

    #[test]
    fn the_position_never_goes_backwards() {
        let mut parser = ProgressParser::default();
        let text = "out_time_us=2500000\nprogress=continue\nout_time_us=1000000\nprogress=end\n";
        assert_eq!(run(&mut parser, text), vec![2.5, 2.5]);
    }

    #[test]
    fn out_time_ms_is_read_as_microseconds() {
        let mut parser = ProgressParser::default();
        assert_eq!(
            run(&mut parser, "out_time_ms=1500000\nprogress=end\n"),
            vec![1.5]
        );
    }

    #[test]
    fn noise_is_ignored() {
        let mut parser = ProgressParser::default();
        assert!(run(&mut parser, "garbage\n=\nfoo=bar\n\n").is_empty());
    }

    #[test]
    fn fraction_is_clamped() {
        assert!((fraction(1.0, 4.0) - 0.25).abs() < f64::EPSILON);
        assert!((fraction(9.0, 4.0) - 1.0).abs() < f64::EPSILON);
        assert!(fraction(-1.0, 4.0).abs() < f64::EPSILON);
        assert!(fraction(1.0, 0.0).abs() < f64::EPSILON);
        assert!(fraction(f64::NAN, 4.0).abs() < f64::EPSILON);
    }

    #[test]
    fn progress_serializes_with_a_phase_tag() {
        let json = serde_json::to_string(&RenderProgress::Normalizing { i: 1, n: 3 }).unwrap();
        assert_eq!(json, r#"{"phase":"normalizing","i":1,"n":3}"#);
        assert_eq!(
            serde_json::to_string(&RenderProgress::Mixing).unwrap(),
            r#"{"phase":"mixing"}"#
        );
        assert_eq!(
            serde_json::to_string(&RenderProgress::Encoding { progress: 0.5 }).unwrap(),
            r#"{"phase":"encoding","progress":0.5}"#
        );
    }

    #[tokio::test]
    async fn cancel_wakes_waiters_and_is_shared_by_clones() {
        let token = CancelToken::new();
        assert!(!token.is_cancelled());
        let other = token.clone();
        let waiter = tokio::spawn(async move { other.cancelled().await });
        tokio::task::yield_now().await;
        token.cancel();
        waiter.await.unwrap();
        assert!(token.is_cancelled());
        // Already cancelled: resolves immediately.
        token.cancelled().await;
    }
}
