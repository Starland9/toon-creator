//! Snapshot tests of the ASS subtitle file (T055): the exact text is the contract with libass,
//! so any change to the look, the safe-zone margins or the karaoke timing shows up in review.

use tc_domain::{
    AssetPath, CharacterId, Episode, Framing, JobId, LanguageTag, Line, Script, Series, Shot,
    ShotId, SubtitlePreset, Take, TakeKind, TakeOrigin, UsdMicros, WordTiming,
};
use tc_render::subtitles::write_ass;
use tc_render::timeline::{SubtitleChunk, SubtitleWord, build_timeline};

fn shot_id() -> ShotId {
    "0193b2c4-0000-7000-8000-0000000000a1".parse().unwrap()
}

fn word(text: &str, start_s: f64, end_s: f64) -> SubtitleWord {
    SubtitleWord {
        text: text.to_owned(),
        start_s,
        end_s,
    }
}

fn chunk(start_s: f64, end_s: f64, words: Vec<SubtitleWord>) -> SubtitleChunk {
    SubtitleChunk {
        shot_id: shot_id(),
        start_s,
        end_s,
        words,
    }
}

#[test]
fn tiktok_bold_without_dialogue() {
    insta::assert_snapshot!(write_ass(&[], SubtitlePreset::TikTokBold, "Luckiest Guy"));
}

#[test]
fn tiktok_bold_two_chunks() {
    let chunks = [
        chunk(
            0.25,
            1.55,
            vec![
                word("Bonjour", 0.25, 0.70),
                word("tout", 0.75, 1.00),
                word("le", 1.05, 1.15),
            ],
        ),
        chunk(
            1.55,
            2.35,
            vec![word("monde", 1.55, 2.00), word("!", 2.00, 2.35)],
        ),
    ];
    insta::assert_snapshot!(write_ass(&chunks, SubtitlePreset::TikTokBold, "Montserrat"));
}

#[test]
fn tiktok_bold_escapes_and_long_times() {
    let chunks = [chunk(
        3723.07,
        3724.5,
        vec![
            word("{\\i1}tag", 3723.07, 3723.5),
            word("a\\Nb", 3723.5, 3724.0),
            word("100%", 3724.0, 3724.5),
        ],
    )];
    insta::assert_snapshot!(write_ass(
        &chunks,
        SubtitlePreset::TikTokBold,
        "Luckiest Guy"
    ));
}

fn path(s: &str) -> AssetPath {
    AssetPath::new(s).unwrap()
}

fn generated(kind: TakeKind, file: &str, duration_s: f32) -> Take {
    let mut take = Take::new(
        kind,
        path(file),
        TakeOrigin::Generated {
            job_id: JobId::new(),
        },
    );
    take.media.duration_s = Some(duration_s);
    take
}

/// From an episode to the ASS file: word timings of the voice, offset by the 0.25 s lead-in,
/// grouped three by three.
#[test]
fn timeline_to_ass_end_to_end() {
    let series = Series::new("Series", LanguageTag::default());
    let mut shot = Shot::new("A kitchen", Framing::Medium);
    let video = generated(TakeKind::Video, "takes/s/video.mp4", 5.0);
    shot.active.video = Some(video.id);
    shot.takes.video.push(video);
    shot.line = Some(Line::new(
        CharacterId::new(),
        "Pas de panique on a tout prévu",
        "calme",
    ));
    let mut voice = generated(TakeKind::Voice, "takes/s/voice.mp3", 2.4);
    let timings = [
        ("Pas", 0.0, 0.2),
        ("de", 0.25, 0.4),
        ("panique", 0.45, 1.0),
        ("on", 1.2, 1.3),
        ("a", 1.35, 1.4),
        ("tout", 1.45, 1.8),
        ("prévu", 1.85, 2.4),
    ];
    voice.media.word_timings = Some(
        timings
            .iter()
            .map(|(w, s, e)| WordTiming {
                word: (*w).to_owned(),
                start_s: *s,
                end_s: *e,
            })
            .collect(),
    );
    shot.active.voice = Some(voice.id);
    shot.takes.voice.push(voice);
    let mut episode = Episode::new(
        series.id,
        "Title",
        "Idea",
        vec![CharacterId::new()],
        UsdMicros::ZERO,
    );
    episode.script = Some(Script { shots: vec![shot] });

    let timeline = build_timeline(&series, &episode).unwrap();
    assert_eq!(timeline.subtitles.len(), 3);
    insta::assert_snapshot!(write_ass(
        &timeline.subtitles,
        episode.edit.subtitles.preset,
        "Luckiest Guy"
    ));
}
