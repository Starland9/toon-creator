//! Video assembly of Toon Creator, driven by ffmpeg as an external process.
//!
//! Provides ffprobe media probing, the timeline model, word-by-word ASS subtitles, audio mixing
//! with ducking, branding overlays, preview and final 1080x1920 export, and the
//! `publication.txt` output. Works offline and never calls a paid service.

pub mod cover;
pub mod ffmpeg;
pub mod probe;
pub mod progress;
pub mod publication;
pub mod render;
pub mod subtitles;
pub mod timeline;

#[cfg(test)]
mod tests {
    #[test]
    fn crate_builds_and_tests_run() {
        assert_eq!(env!("CARGO_PKG_NAME"), "tc-render");
    }
}
