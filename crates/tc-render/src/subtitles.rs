//! Word-by-word karaoke subtitles as an ASS (Advanced SubStation Alpha) file.
//!
//! [`write_ass`] turns the subtitle chunks of a [`Timeline`](crate::timeline::Timeline) into a
//! complete ASS document, burnt in later with `-vf "ass=subs.ass:fontsdir=fonts"` (research.md
//! §R5). One `Dialogue` per chunk; every word carries a `{\kNN}` tag (centiseconds) so the word
//! being spoken switches from the "not yet spoken" colour to the "spoken" colour.
//!
//! The `TikTokBold` preset draws big bold white text with a thick black outline, the spoken word
//! in yellow, inside the TikTok safe zone: `Alignment=2` (bottom centre), `MarginL=120`,
//! `MarginR=180`, `MarginV=660` on a 1080x1920 canvas (the text box spans x 120-900, and its
//! bottom edge sits 660 px above the bottom of the frame).
//!
//! Pure: no file or process access.

use tc_domain::SubtitlePreset;

use crate::timeline::SubtitleChunk;

/// Width of the ASS canvas (`PlayResX`); subtitles are authored for a 1080x1920 frame.
pub const PLAY_RES_X: u32 = 1080;
/// Height of the ASS canvas (`PlayResY`).
pub const PLAY_RES_Y: u32 = 1920;

/// Family used when the caller passes an empty font name (the bundled readable fallback).
const FALLBACK_FONT: &str = "Montserrat";

/// Look of a subtitle preset, as the fields of an ASS `Style:` line.
struct Look {
    font_size: u32,
    bold: bool,
    /// Colour of the word being spoken and of the words already spoken (`&HAABBGGRR`).
    spoken: &'static str,
    /// Colour of the words not yet spoken.
    upcoming: &'static str,
    outline_colour: &'static str,
    back_colour: &'static str,
    outline: u32,
    shadow: u32,
    alignment: u32,
    margin_l: u32,
    margin_r: u32,
    margin_v: u32,
}

impl Look {
    fn of(preset: SubtitlePreset) -> Self {
        match preset {
            SubtitlePreset::TikTokBold => Self {
                font_size: 78,
                bold: true,
                spoken: "&H0000E5FF",
                upcoming: "&H00FFFFFF",
                outline_colour: "&H00000000",
                back_colour: "&H00000000",
                outline: 6,
                shadow: 0,
                // Bottom centre; the box spans x 120-900 and ends 660 px above the bottom edge.
                alignment: 2,
                margin_l: 120,
                margin_r: 180,
                margin_v: 660,
            },
        }
    }

    fn style_line(&self, font_family: &str) -> String {
        format!(
            "Style: Default,{font},{size},{spoken},{upcoming},{outline_colour},{back},{bold},0,0,0,100,100,0,0,1,{outline},{shadow},{alignment},{ml},{mr},{mv},1",
            font = style_font(font_family),
            size = self.font_size,
            spoken = self.spoken,
            upcoming = self.upcoming,
            outline_colour = self.outline_colour,
            back = self.back_colour,
            bold = if self.bold { -1 } else { 0 },
            outline = self.outline,
            shadow = self.shadow,
            alignment = self.alignment,
            ml = self.margin_l,
            mr = self.margin_r,
            mv = self.margin_v,
        )
    }
}

/// A font family usable inside a comma-separated `Style:` line.
pub(crate) fn style_font(font_family: &str) -> String {
    let cleaned: String = font_family
        .chars()
        .map(|c| if c == ',' || c.is_control() { ' ' } else { c })
        .collect();
    let cleaned = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    if cleaned.is_empty() {
        FALLBACK_FONT.to_owned()
    } else {
        cleaned
    }
}

/// Seconds as whole centiseconds, rounded to nearest; negative and non-finite values give 0.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn centiseconds(seconds: f64) -> u64 {
    if seconds.is_finite() && seconds > 0.0 {
        (seconds * 100.0).round() as u64
    } else {
        0
    }
}

/// Formats seconds as an ASS timestamp `H:MM:SS.cc` (centisecond precision, rounded to the
/// nearest centisecond; negative and non-finite values give `0:00:00.00`).
#[must_use]
pub fn format_time(seconds: f64) -> String {
    format_centiseconds(centiseconds(seconds))
}

fn format_centiseconds(total: u64) -> String {
    let hours = total / 360_000;
    let minutes = total % 360_000 / 6_000;
    let secs = total % 6_000 / 100;
    let cs = total % 100;
    format!("{hours}:{minutes:02}:{secs:02}.{cs:02}")
}

/// Escapes text for the `Text` field of a `Dialogue`: braces cannot open override blocks, a
/// backslash cannot start `\N`-like codes (a zero-width space follows it), line breaks and tabs
/// become one space and other control characters are dropped.
#[must_use]
pub fn escape_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\u{200B}"),
            '{' => out.push_str("\\{"),
            '}' => out.push_str("\\}"),
            '\n' | '\r' | '\t' | '\u{85}' | '\u{2028}' | '\u{2029}' => {
                if !out.ends_with(' ') {
                    out.push(' ');
                }
            }
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

/// Writes a complete ASS file for `chunks` in the look of `preset`, with text set in
/// `font_family` (a family name known to fontconfig or present in the `fontsdir`).
///
/// Each chunk becomes one `Dialogue` from the start of its first word to the end of its last.
/// A word's `{\kNN}` lasts until the next word starts (so a pause stays highlighted with the
/// word before it) and the last word's lasts until the chunk ends: the durations, in rounded
/// centiseconds, add up exactly to the span of the `Dialogue`. Chunks without any word are
/// skipped.
#[must_use]
pub fn write_ass(chunks: &[SubtitleChunk], preset: SubtitlePreset, font_family: &str) -> String {
    let look = Look::of(preset);
    let mut ass = format!(
        "[Script Info]\n\
         ; Generated by Toon Creator\n\
         ScriptType: v4.00+\n\
         PlayResX: {PLAY_RES_X}\n\
         PlayResY: {PLAY_RES_Y}\n\
         ScaledBorderAndShadow: yes\n\
         WrapStyle: 0\n\
         \n\
         [V4+ Styles]\n\
         Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding\n\
         {style}\n\
         \n\
         [Events]\n\
         Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n",
        style = look.style_line(font_family),
    );
    for chunk in chunks {
        if let Some(line) = dialogue(chunk) {
            ass.push_str(&line);
            ass.push('\n');
        }
    }
    ass
}

/// The `Dialogue:` line of a chunk, `None` when it has no displayable word.
fn dialogue(chunk: &SubtitleChunk) -> Option<String> {
    let words: Vec<(String, u64)> = chunk
        .words
        .iter()
        .map(|w| (escape_text(w.text.trim()), centiseconds(w.start_s)))
        .filter(|(text, _)| !text.trim().is_empty())
        .collect();
    if words.is_empty() {
        return None;
    }
    let start_cs = centiseconds(chunk.start_s);
    let end_cs = centiseconds(chunk.end_s).max(start_cs);
    let span = end_cs - start_cs;

    // Offset of each word from the start of the dialogue: the first word starts with it, the
    // others never go backwards nor past the end.
    let mut offsets: Vec<u64> = Vec::with_capacity(words.len());
    for (i, (_, word_start_cs)) in words.iter().enumerate() {
        let offset = if i == 0 {
            0
        } else {
            word_start_cs
                .saturating_sub(start_cs)
                .min(span)
                .max(offsets[i - 1])
        };
        offsets.push(offset);
    }

    let mut text = String::new();
    for (i, (word, _)) in words.iter().enumerate() {
        let next = offsets.get(i + 1).copied().unwrap_or(span);
        if i > 0 {
            text.push(' ');
        }
        text.push_str(&format!("{{\\k{}}}{word}", next - offsets[i]));
    }
    Some(format!(
        "Dialogue: 0,{},{},Default,,0,0,0,,{text}",
        format_centiseconds(start_cs),
        format_centiseconds(end_cs),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::timeline::SubtitleWord;
    use tc_domain::ShotId;

    fn word(text: &str, start_s: f64, end_s: f64) -> SubtitleWord {
        SubtitleWord {
            text: text.to_owned(),
            start_s,
            end_s,
        }
    }

    fn chunk(start_s: f64, end_s: f64, words: Vec<SubtitleWord>) -> SubtitleChunk {
        SubtitleChunk {
            shot_id: ShotId::new(),
            start_s,
            end_s,
            words,
        }
    }

    fn dialogues(ass: &str) -> Vec<&str> {
        ass.lines().filter(|l| l.starts_with("Dialogue:")).collect()
    }

    /// The `{\kNN}` durations of a Dialogue line.
    fn k_values(line: &str) -> Vec<u64> {
        line.split("{\\k")
            .skip(1)
            .map(|part| part.split('}').next().unwrap().parse().unwrap())
            .collect()
    }

    // --- time formatting --------------------------------------------------------------------

    #[test]
    fn times_are_formatted_as_h_mm_ss_cc() {
        assert_eq!(format_time(0.0), "0:00:00.00");
        assert_eq!(format_time(0.25), "0:00:00.25");
        assert_eq!(format_time(1.5), "0:00:01.50");
        assert_eq!(format_time(59.99), "0:00:59.99");
        assert_eq!(format_time(60.0), "0:01:00.00");
        assert_eq!(format_time(75.42), "0:01:15.42");
        assert_eq!(format_time(3600.0), "1:00:00.00");
        assert_eq!(format_time(3723.07), "1:02:03.07");
        assert_eq!(format_time(36000.0), "10:00:00.00");
    }

    #[test]
    fn times_round_to_the_nearest_centisecond() {
        assert_eq!(format_time(1.234), "0:00:01.23");
        assert_eq!(format_time(1.236), "0:00:01.24");
        // Rounding may carry into the seconds, minutes and hours.
        assert_eq!(format_time(59.996), "0:01:00.00");
        assert_eq!(format_time(3599.999), "1:00:00.00");
    }

    #[test]
    fn odd_times_are_clamped_to_zero() {
        assert_eq!(format_time(-3.0), "0:00:00.00");
        assert_eq!(format_time(f64::NAN), "0:00:00.00");
        assert_eq!(format_time(f64::NEG_INFINITY), "0:00:00.00");
    }

    // --- escaping ---------------------------------------------------------------------------

    #[test]
    fn plain_text_is_left_alone() {
        assert_eq!(escape_text("Bonjour, ça va ?"), "Bonjour, ça va ?");
        assert_eq!(escape_text("héhé 🎉"), "héhé 🎉");
    }

    #[test]
    fn braces_cannot_open_override_blocks() {
        assert_eq!(escape_text("{\\b1}hi}"), "\\{\\\u{200B}b1\\}hi\\}");
        assert_eq!(escape_text("a{b}c"), "a\\{b\\}c");
    }

    #[test]
    fn backslashes_cannot_start_codes() {
        // `\N` would be a line break, `\h` a hard space: a zero-width space defuses them.
        assert_eq!(escape_text("a\\Nb"), "a\\\u{200B}Nb");
        assert!(!escape_text("\\N\\n\\h").contains("\\N"));
    }

    #[test]
    fn line_breaks_and_controls_become_spaces() {
        assert_eq!(escape_text("a\nb"), "a b");
        assert_eq!(escape_text("a\r\nb"), "a b");
        assert_eq!(escape_text("a\t\tb"), "a b");
        assert_eq!(escape_text("a\u{0}b"), "ab");
    }

    // --- the file ---------------------------------------------------------------------------

    #[test]
    fn the_header_declares_the_safe_zone_style() {
        let ass = write_ass(&[], SubtitlePreset::TikTokBold, "Luckiest Guy");
        assert!(ass.starts_with("[Script Info]\n"));
        for expected in [
            "ScriptType: v4.00+",
            "PlayResX: 1080",
            "PlayResY: 1920",
            "ScaledBorderAndShadow: yes",
            "[V4+ Styles]",
            "[Events]",
        ] {
            assert!(ass.contains(expected), "missing {expected}: {ass}");
        }
        let style = ass
            .lines()
            .find(|l| l.starts_with("Style:"))
            .expect("a style");
        // Name, font, size, primary (spoken), secondary (not yet spoken), outline, back, bold, …
        assert_eq!(
            style,
            "Style: Default,Luckiest Guy,78,&H0000E5FF,&H00FFFFFF,&H00000000,&H00000000,-1,0,0,0,100,100,0,0,1,6,0,2,120,180,660,1"
        );
        assert!(dialogues(&ass).is_empty());
        assert!(ass.ends_with('\n'));
    }

    #[test]
    fn the_font_family_cannot_break_the_style_line() {
        let ass = write_ass(&[], SubtitlePreset::TikTokBold, "Bad,Font\nName");
        let style = ass.lines().find(|l| l.starts_with("Style:")).unwrap();
        assert!(
            style.starts_with("Style: Default,Bad Font Name,78,"),
            "{style}"
        );
        let ass = write_ass(&[], SubtitlePreset::TikTokBold, "  ");
        let style = ass.lines().find(|l| l.starts_with("Style:")).unwrap();
        assert!(
            style.starts_with("Style: Default,Montserrat,78,"),
            "{style}"
        );
    }

    #[test]
    fn a_chunk_becomes_one_karaoke_dialogue() {
        let chunks = [chunk(
            1.0,
            2.5,
            vec![
                word("Hello", 1.0, 1.4),
                word("brave", 1.5, 2.0),
                word("world", 2.0, 2.5),
            ],
        )];
        let ass = write_ass(&chunks, SubtitlePreset::TikTokBold, "Montserrat");
        assert_eq!(
            dialogues(&ass),
            [
                "Dialogue: 0,0:00:01.00,0:00:02.50,Default,,0,0,0,,{\\k50}Hello {\\k50}brave {\\k50}world"
            ]
        );
    }

    #[test]
    fn a_pause_stays_with_the_word_before_it() {
        // "one" is spoken 0.0-0.3, then silence until "two" at 0.5: the highlight of "one" holds
        // until 0.5 so that the durations add up to the chunk span.
        let chunks = [chunk(
            0.0,
            0.9,
            vec![word("one", 0.0, 0.3), word("two", 0.5, 0.9)],
        )];
        let ass = write_ass(&chunks, SubtitlePreset::TikTokBold, "Montserrat");
        assert_eq!(k_values(dialogues(&ass)[0]), [50, 40]);
    }

    #[test]
    fn karaoke_durations_always_add_up_to_the_chunk_span() {
        // Awkward fractions: each rounded on its own they would drift from the 1.37 s span.
        let chunks = [chunk(
            10.004,
            11.374,
            vec![
                word("a", 10.004, 10.337),
                word("b", 10.337, 10.671),
                word("c", 10.671, 11.004),
                word("d", 11.004, 11.374),
            ],
        )];
        let ass = write_ass(&chunks, SubtitlePreset::TikTokBold, "Montserrat");
        let line = dialogues(&ass)[0];
        let span_cs = 1137 - 1000; // round(11.374 * 100) - round(10.004 * 100)
        assert_eq!(k_values(line).iter().sum::<u64>(), span_cs);
        assert!(line.contains("0:00:10.00,0:00:11.37"), "{line}");
    }

    #[test]
    fn a_word_that_starts_too_early_or_unordered_keeps_the_sum() {
        let chunks = [chunk(
            1.0,
            2.0,
            vec![
                word("early", 0.5, 1.2),
                word("late", 1.9, 2.4),
                word("back", 1.5, 2.0),
            ],
        )];
        let ass = write_ass(&chunks, SubtitlePreset::TikTokBold, "Montserrat");
        let ks = k_values(dialogues(&ass)[0]);
        assert_eq!(ks.len(), 3);
        assert_eq!(ks.iter().sum::<u64>(), 100);
        assert_eq!(ks, [90, 0, 10]);
    }

    #[test]
    fn words_are_escaped_and_empty_chunks_skipped() {
        let chunks = [
            chunk(0.0, 1.0, vec![]),
            chunk(
                1.0,
                2.0,
                vec![word("{x}", 1.0, 1.5), word("a\\Nb", 1.5, 2.0)],
            ),
        ];
        let ass = write_ass(&chunks, SubtitlePreset::TikTokBold, "Montserrat");
        let lines = dialogues(&ass);
        assert_eq!(lines.len(), 1);
        assert!(
            lines[0].ends_with("{\\k50}\\{x\\} {\\k50}a\\\u{200B}Nb"),
            "{}",
            lines[0]
        );
    }

    #[test]
    fn chunks_keep_their_order() {
        let chunks = [
            chunk(0.0, 1.0, vec![word("one", 0.0, 1.0)]),
            chunk(1.0, 2.0, vec![word("two", 1.0, 2.0)]),
        ];
        let ass = write_ass(&chunks, SubtitlePreset::TikTokBold, "Montserrat");
        let lines = dialogues(&ass);
        assert!(lines[0].contains("one") && lines[1].contains("two"));
    }
}
