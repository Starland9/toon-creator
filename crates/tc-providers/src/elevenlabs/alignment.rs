//! From ElevenLabs' per-character alignment to word timings (subtitles).
//!
//! `with-timestamps` answers carry two alignments: `alignment` follows the text that was sent
//! (digits stay digits) and `normalized_alignment` follows the text as it was spoken
//! (`12` becomes `douze`). Subtitles show the original words, so the original is preferred and
//! the normalized one is only a fallback. When neither is usable (models that do not support
//! timestamps answer `null`), there are no word timings and the engine spreads the words
//! uniformly over the duration of the audio.

use serde::Deserialize;
use serde_json::Value;
use tc_domain::WordTiming;

/// Characters that open and close an audio tag (`[laughs]`).
const TAG_OPEN: char = '[';
const TAG_CLOSE: char = ']';

/// The three parallel arrays of an alignment.
#[derive(Debug, Deserialize)]
struct Alignment {
    characters: Vec<String>,
    character_start_times_seconds: Vec<f64>,
    character_end_times_seconds: Vec<f64>,
}

/// One character with its times.
struct Timed {
    ch: char,
    start_s: f64,
    end_s: f64,
}

/// Groups a per-character alignment into words.
///
/// - A word is a run of non-whitespace characters, so punctuation and apostrophes stay attached
///   (`C'est`, `monde.`, `2,5`). A punctuation mark that follows a space, as French typography
///   writes ` !`, is a word of its own, exactly as `split_whitespace` would give it.
/// - Audio tags such as `[laughs]` or `[whispers softly]` (up to the next `]`) are not spoken
///   text: they are removed and separate the words around them. A `[` with no closing `]` is
///   ordinary text.
/// - An entry of `characters` is normally one character; if it holds several, they share the
///   times of the entry. The three slices are read up to the shortest one.
/// - A word starts when its first character starts and ends when its last one ends; times are
///   never negative and a word never ends before it starts.
pub fn words_from_alignment<S: AsRef<str>>(
    characters: &[S],
    starts_s: &[f64],
    ends_s: &[f64],
) -> Vec<WordTiming> {
    let timed: Vec<Timed> = characters
        .iter()
        .zip(starts_s)
        .zip(ends_s)
        .flat_map(|((entry, &start_s), &end_s)| {
            entry
                .as_ref()
                .chars()
                .map(move |ch| Timed { ch, start_s, end_s })
        })
        .collect();

    let mut words = Vec::new();
    let mut current: Option<(String, f64, f64)> = None;
    let mut flush = |current: &mut Option<(String, f64, f64)>| {
        if let Some((word, start_s, end_s)) = current.take() {
            words.push(word_timing(word, start_s, end_s));
        }
    };

    let last_close = timed
        .iter()
        .rposition(|candidate| candidate.ch == TAG_CLOSE);
    let mut index = 0;
    while index < timed.len() {
        let character = &timed[index];
        // The `last_close` guard keeps a text full of unclosed `[` linear.
        if character.ch == TAG_OPEN
            && last_close.is_some_and(|last| last > index)
            && let Some(close) = timed[index + 1..]
                .iter()
                .position(|candidate| candidate.ch == TAG_CLOSE)
        {
            flush(&mut current);
            index += close + 2;
            continue;
        }
        if character.ch.is_whitespace() {
            flush(&mut current);
        } else {
            let (word, _, end_s) =
                current.get_or_insert_with(|| (String::new(), character.start_s, character.end_s));
            word.push(character.ch);
            *end_s = character.end_s;
        }
        index += 1;
    }
    flush(&mut current);
    words
}

fn word_timing(word: String, start_s: f64, end_s: f64) -> WordTiming {
    let start_s = if start_s.is_finite() {
        start_s.max(0.0)
    } else {
        0.0
    };
    let end_s = if end_s.is_finite() {
        end_s.max(start_s)
    } else {
        start_s
    };
    // Seconds of an audio take: far below the precision limits of f32.
    WordTiming {
        word,
        start_s: start_s as f32,
        end_s: end_s as f32,
    }
}

/// Words of one alignment value (`null`, a wrong shape or an alignment with no word give none).
fn words_of(alignment: &Value) -> Option<Vec<WordTiming>> {
    let alignment = Alignment::deserialize(alignment).ok()?;
    let words = words_from_alignment(
        &alignment.characters,
        &alignment.character_start_times_seconds,
        &alignment.character_end_times_seconds,
    );
    (!words.is_empty()).then_some(words)
}

/// Word timings of a `with-timestamps` answer: from `alignment` (the text as sent), else from
/// `normalized_alignment`, else `None`. Never fails: the audio was paid for, a malformed
/// alignment only costs the precise subtitle timing.
pub(super) fn word_timings(
    alignment: Option<&Value>,
    normalized_alignment: Option<&Value>,
) -> Option<Vec<WordTiming>> {
    alignment
        .and_then(words_of)
        .or_else(|| normalized_alignment.and_then(words_of))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// One entry per character of `text`, `step` seconds each, no gap.
    fn per_char(text: &str, step: f64) -> (Vec<String>, Vec<f64>, Vec<f64>) {
        let characters: Vec<String> = text.chars().map(String::from).collect();
        let starts = (0..characters.len()).map(|i| i as f64 * step).collect();
        let ends = (1..=characters.len()).map(|i| i as f64 * step).collect();
        (characters, starts, ends)
    }

    fn words(text: &str) -> Vec<WordTiming> {
        let (characters, starts, ends) = per_char(text, 0.05);
        words_from_alignment(&characters, &starts, &ends)
    }

    fn texts(timings: &[WordTiming]) -> Vec<&str> {
        timings.iter().map(|w| w.word.as_str()).collect()
    }

    fn assert_span(timing: &WordTiming, word: &str, start_s: f32, end_s: f32) {
        assert_eq!(timing.word, word);
        assert!(
            (timing.start_s - start_s).abs() < 1e-4 && (timing.end_s - end_s).abs() < 1e-4,
            "{word}: expected {start_s}..{end_s}, got {}..{}",
            timing.start_s,
            timing.end_s
        );
    }

    fn alignment_json(text: &str, step: f64) -> Value {
        let (characters, starts, ends) = per_char(text, step);
        json!({
            "characters": characters,
            "character_start_times_seconds": starts,
            "character_end_times_seconds": ends,
        })
    }

    #[test]
    fn french_text_keeps_apostrophes_and_a_spaced_exclamation_mark() {
        let timings = words("C'est l'heure !");
        assert_eq!(texts(&timings), ["C'est", "l'heure", "!"]);
        // "C'est" = characters 0..5, "l'heure" = 6..13, "!" = 14.
        assert_span(&timings[0], "C'est", 0.0, 0.25);
        assert_span(&timings[1], "l'heure", 0.30, 0.65);
        assert_span(&timings[2], "!", 0.70, 0.75);
    }

    #[test]
    fn punctuation_stays_attached_to_its_word() {
        let timings = words("Bonjour, ça va ? Oui... « d'accord » !");
        assert_eq!(
            texts(&timings),
            [
                "Bonjour,", "ça", "va", "?", "Oui...", "«", "d'accord", "»", "!"
            ]
        );
        let glued = words("Quoi?! Non.");
        assert_eq!(texts(&glued), ["Quoi?!", "Non."]);
    }

    #[test]
    fn numbers_are_words_like_any_other() {
        let timings = words("Il est 18 h 30, soit 2,5 fois 1.000 €.");
        assert_eq!(
            texts(&timings),
            [
                "Il", "est", "18", "h", "30,", "soit", "2,5", "fois", "1.000", "€."
            ]
        );
    }

    #[test]
    fn audio_tags_are_removed_and_act_as_separators() {
        let timings = words("[laughs] Bonjour [whispers softly] tout le monde[sighs].");
        assert_eq!(texts(&timings), ["Bonjour", "tout", "le", "monde", "."]);
        // "Bonjour" starts after "[laughs] " (9 characters).
        assert_span(&timings[0], "Bonjour", 0.45, 0.80);

        let glued = words("Salut[pause]tout le monde");
        assert_eq!(texts(&glued), ["Salut", "tout", "le", "monde"]);

        let tags_only = words("[laughs] [sighs]");
        assert!(tags_only.is_empty());
    }

    #[test]
    fn an_unclosed_bracket_is_ordinary_text() {
        assert_eq!(texts(&words("a [b c")), ["a", "[b", "c"]);
        assert_eq!(texts(&words("un ] deux")), ["un", "]", "deux"]);
        assert_eq!(texts(&words("[")), ["["]);
    }

    #[test]
    fn any_run_of_whitespace_separates_words() {
        let timings = words("a  b\n\tc\u{a0}d\u{202f}!   ");
        assert_eq!(texts(&timings), ["a", "b", "c", "d", "!"]);
        // Leading blanks do not shift the first word's start.
        let leading = words("   salut");
        assert_span(&leading[0], "salut", 0.15, 0.40);
    }

    #[test]
    fn nothing_to_group_gives_no_word() {
        assert!(words("").is_empty());
        assert!(words("   \n ").is_empty());
        let empty: [&str; 0] = [];
        assert!(words_from_alignment(&empty, &[], &[]).is_empty());
    }

    #[test]
    fn multibyte_characters_and_multi_character_entries_are_kept() {
        let timings = words("Œuf à l'été 🙂 !");
        assert_eq!(texts(&timings), ["Œuf", "à", "l'été", "🙂", "!"]);
        // An entry may hold several characters: they share its times.
        let timings = words_from_alignment(
            &["ab", " ", "c", "\r\n", "d"],
            &[0.0, 0.2, 0.3, 0.4, 0.5],
            &[0.2, 0.3, 0.4, 0.5, 0.6],
        );
        assert_eq!(texts(&timings), ["ab", "c", "d"]);
        assert_span(&timings[0], "ab", 0.0, 0.2);
    }

    #[test]
    fn mismatched_lengths_use_the_common_prefix() {
        let characters = ["a", "b", " ", "c", "d"];
        let timings = words_from_alignment(&characters, &[0.0, 0.1, 0.2], &[0.1, 0.2, 0.3, 0.4]);
        assert_eq!(texts(&timings), ["ab"]);
    }

    #[test]
    fn timings_are_never_negative_nor_reversed() {
        let timings = words_from_alignment(&["a", "b"], &[-0.5, 0.3], &[0.1, 0.2]);
        assert_eq!(timings.len(), 1);
        assert!(timings[0].start_s >= 0.0);
        assert!(timings[0].end_s >= timings[0].start_s);
        let reversed = words_from_alignment(&["a"], &[0.4], &[0.1]);
        assert_span(&reversed[0], "a", 0.4, 0.4);
    }

    #[test]
    fn the_original_alignment_wins_over_the_normalized_one() {
        let original = alignment_json("Il est 12 h", 0.1);
        let normalized = alignment_json("Il est douze heures", 0.1);
        let timings = word_timings(Some(&original), Some(&normalized)).unwrap();
        assert_eq!(texts(&timings), ["Il", "est", "12", "h"]);
    }

    #[test]
    fn the_normalized_alignment_is_the_fallback() {
        let normalized = alignment_json("Il est douze heures", 0.1);
        for unusable in [
            None,
            Some(json!(null)),
            Some(json!({})),
            Some(
                json!({"characters": [], "character_start_times_seconds": [], "character_end_times_seconds": []}),
            ),
            Some(json!({"characters": "oops", "character_start_times_seconds": 1})),
            Some(alignment_json("[laughs]", 0.1)),
        ] {
            let timings = word_timings(unusable.as_ref(), Some(&normalized))
                .unwrap_or_else(|| panic!("fallback expected for {unusable:?}"));
            assert_eq!(texts(&timings), ["Il", "est", "douze", "heures"]);
        }
    }

    #[test]
    fn no_usable_alignment_means_no_timings() {
        assert_eq!(word_timings(None, None), None);
        assert_eq!(word_timings(Some(&json!(null)), Some(&json!(null))), None);
        assert_eq!(
            word_timings(Some(&json!({"characters": 3})), Some(&json!([1, 2]))),
            None
        );
    }
}
