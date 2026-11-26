//! Sample series and episodes for tests.
//!
//! [`TestSeries::mr_lonely`] builds the series of the product's first user (« Mr Lonely
//! Comedy »: two characters with voices, one set, a complete branding and one background
//! track); [`TestEpisode`] builds an episode of it at each pipeline stage. Both give in-memory
//! domain values (`validate()`-clean, no I/O, no ffmpeg) plus the list of media files the values
//! refer to, and can write themselves as a folder following data-model.md section 1 with plain
//! `std::fs` and `serde_json`, so they do not depend on the store's repositories.
//!
//! Writing the media needs `ffmpeg` (see [`crate::media`]); it panics with a readable message
//! when ffmpeg is missing, so start such tests with `tc_testkit::require_ffmpeg!()`.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use tc_domain::{
    AssetPath, AudioClip, BackgroundMusic, Branding, Character, CharacterId, EditDecisions,
    EndCard, Episode, Fingerprint, Framing, Intro, JobId, LanguageTag, Line, Logo, MediaMeta,
    ModelRef, MusicOrigin, ProviderId, Publication, Script, Series, SetLocation, Shot, StageAction,
    Take, TakeCost, TakeId, TakeKind, TakeOrigin, UsdMicros, VisualStyle, VoiceAssignment,
    VoiceSettings, WordTiming,
};

use crate::media::{self, AudioFormat};

/// Name of the sample series.
pub const MR_LONELY_NAME: &str = "Mr Lonely Comedy";
/// Default budget cap of the sample series and its episodes, in dollars.
const BUDGET_CAP_DOLLARS: i64 = 25;
/// Size of the sample key images and clips (9:16, small so that ffmpeg stays fast).
const FRAME: (u32, u32) = (360, 640);
/// Seconds of the sample video clips.
const CLIP_SECS: f32 = 1.0;

// -------------------------------------------------------------------------------------------------
// Media files
// -------------------------------------------------------------------------------------------------

/// How a sample media file is generated (with [`crate::media`]).
#[derive(Debug, Clone, PartialEq)]
pub enum AssetKind {
    /// A solid-colour PNG.
    Png {
        /// Width in pixels.
        w: u32,
        /// Height in pixels.
        h: u32,
        /// Fill colour.
        rgb: [u8; 3],
    },
    /// An MP3 sine tone.
    Audio {
        /// Duration in seconds.
        secs: f32,
    },
    /// An H.264 MP4 test pattern.
    Video {
        /// Duration in seconds.
        secs: f32,
        /// Width in pixels (even).
        w: u32,
        /// Height in pixels (even).
        h: u32,
        /// Mux a sine track in.
        with_audio: bool,
    },
}

/// A media file a sample document refers to: its path relative to the document's folder and how
/// to generate it.
#[derive(Debug, Clone, PartialEq)]
pub struct TestAsset {
    /// Path relative to the folder of the JSON that references it (an `AssetPath` of the
    /// document).
    pub path: AssetPath,
    /// How to generate the file.
    pub kind: AssetKind,
}

impl TestAsset {
    fn new(path: &str, kind: AssetKind) -> Self {
        Self {
            path: AssetPath::new(path).expect("a valid sample asset path"),
            kind,
        }
    }

    /// Generates the file at `root/<path>` (creating its folders) and returns that path.
    ///
    /// # Panics
    /// When ffmpeg is missing or fails, or when the path's extension does not match the kind.
    pub fn write_into(&self, root: &Path) -> io::Result<PathBuf> {
        let full = root.join(self.path.as_path());
        let parent = full
            .parent()
            .expect("an asset path has a parent folder")
            .to_path_buf();
        fs::create_dir_all(&parent)?;
        let name = self.path.file_name();
        let written = match &self.kind {
            AssetKind::Png { w, h, rgb } => media::make_png(&parent, name, *w, *h, *rgb),
            AssetKind::Audio { secs } => media::make_audio(&parent, name, *secs, AudioFormat::Mp3),
            AssetKind::Video {
                secs,
                w,
                h,
                with_audio,
            } => media::make_video(&parent, name, *secs, *w, *h, *with_audio),
        };
        assert_eq!(
            written, full,
            "the extension of {} does not match {:?}",
            self.path, self.kind
        );
        Ok(full)
    }
}

fn write_assets(assets: &[TestAsset], root: &Path) -> io::Result<()> {
    for asset in assets {
        asset.write_into(root)?;
    }
    Ok(())
}

/// Writes a pretty-printed JSON document (two-space indent, ending with a newline: the on-disk
/// format of contracts/project-format.md) and returns `path`.
fn write_text(path: PathBuf, json: serde_json::Result<String>) -> io::Result<PathBuf> {
    let mut text = json.map_err(io::Error::other)?;
    text.push('\n');
    fs::write(&path, text)?;
    Ok(path)
}

fn asset_path(path: impl AsRef<str>) -> AssetPath {
    AssetPath::new(path.as_ref()).expect("a valid sample asset path")
}

// -------------------------------------------------------------------------------------------------
// The series
// -------------------------------------------------------------------------------------------------

/// A sample series and the media files it refers to.
#[derive(Debug, Clone, PartialEq)]
pub struct TestSeries {
    /// The series. `characters[0]` is « Mr Lonely », `characters[1]` « Bleu », `sets[0]` the
    /// « Salon au rideau jaune ».
    pub series: Series,
    /// Every file the series refers to (character, set and style images, branding, music).
    pub assets: Vec<TestAsset>,
}

impl TestSeries {
    /// « Mr Lonely Comedy » (`fr-FR`): a bible, a visual style, two characters with library
    /// voices (fake ids `test-voice-...`), one set, a complete branding (logo, intro and end
    /// card with audio excerpts of one branding audio file) and one imported background track.
    /// Ids are fresh at each call; no file is touched.
    pub fn mr_lonely() -> Self {
        let mut series = Series::new(MR_LONELY_NAME, LanguageTag::default());
        let mut assets = Vec::new();
        let mut png = |path: &str, w: u32, h: u32, rgb: [u8; 3]| {
            assets.push(TestAsset::new(path, AssetKind::Png { w, h, rgb }));
            asset_path(path)
        };

        series.bible =
            "Mr Lonely est un quinquagénaire blasé qui vit seul dans un salon années 70 \
                        au rideau jaune. Son téléphone rose sonne sans cesse et personne n'est \
                        jamais au bout du fil. Bleu, la perruche sarcastique, répète tout en pire. \
                        Registre : comique absurde, phrases courtes, deadpan. Running gag : le \
                        fauteuil orange qui ne sert jamais à s'asseoir."
                .to_owned();
        series.default_budget_cap = Some(UsdMicros::from_dollars(BUDGET_CAP_DOLLARS));
        series.style = VisualStyle {
            prompt: "Dessin animé 2D, gros contours noirs, aplats de couleurs vives, décors \
                     années 70, expressions exagérées."
                .to_owned(),
            images: vec![png("style/style-01.png", 512, 512, [240, 200, 60])],
        };

        let mut mr_lonely = Character::new(
            "Mr Lonely",
            "Quinquagénaire en peignoir bleu, moustache tombante, regard fatigué.",
        );
        mr_lonely.reference_images = vec![png(
            &format!("characters/{}/ref-01.png", mr_lonely.id),
            512,
            512,
            [70, 90, 160],
        )];
        mr_lonely.voice = Some(VoiceAssignment::library(
            provider("elevenlabs"),
            "test-voice-mr-lonely",
            "Roger (test)",
        ));

        let mut bleu = Character::new(
            "Bleu",
            "Perruche bleue sarcastique, perchée sur le dossier du fauteuil orange.",
        );
        bleu.reference_images = vec![png(
            &format!("characters/{}/ref-01.png", bleu.id),
            512,
            512,
            [40, 150, 220],
        )];
        let mut bleu_voice =
            VoiceAssignment::library(provider("elevenlabs"), "test-voice-bleu", "Laura (test)");
        bleu_voice.settings = VoiceSettings {
            stability: 0.4,
            similarity: 0.8,
            style: 0.2,
            speed: 1.1,
        };
        bleu.voice = Some(bleu_voice);
        series.characters = vec![mr_lonely, bleu];

        let mut salon = SetLocation::new(
            "Salon au rideau jaune",
            "Salon années 70, rideau jaune moutarde, fauteuil orange, téléphone rose sur le guéridon.",
        );
        salon.reference_images = vec![png(
            &format!("sets/{}/ref-01.png", salon.id),
            512,
            512,
            [230, 190, 40],
        )];
        series.sets = vec![salon];

        let jingle = asset_path("branding/audio-01.mp3");
        let logo = Logo::new(png("branding/logo.png", 256, 256, [250, 250, 250]));
        let intro = Intro::new(
            png("branding/intro.png", 540, 960, [20, 20, 60]),
            Some(AudioClip::new(jingle.clone(), 0.0, 2.0)),
        );
        let end_card = EndCard::new(
            png("branding/endcard.png", 540, 960, [60, 20, 20]),
            Some(AudioClip::new(jingle.clone(), 2.0, 3.5)),
        );
        series.branding = Some(Branding {
            logo: Some(logo),
            intro: Some(intro),
            end_card: Some(end_card),
            audio_files: vec![jingle],
        });
        series.background_music = vec![BackgroundMusic {
            file: asset_path("music/music-01.mp3"),
            title: "Générique doux".to_owned(),
            origin: MusicOrigin::Imported {
                rights_confirmed: true,
            },
        }];

        assets.push(TestAsset::new(
            "branding/audio-01.mp3",
            AssetKind::Audio { secs: 4.0 },
        ));
        assets.push(TestAsset::new(
            "music/music-01.mp3",
            AssetKind::Audio { secs: 3.0 },
        ));
        Self { series, assets }
    }

    /// The `<slug>-<id8>` folder name of the series (`mr-lonely-comedy-0193b2c4`).
    pub fn folder_name(&self) -> String {
        tc_store::folder_name(&self.series.name, &self.series.id.short())
    }

    /// Makes `dir` a valid series folder: creates it, generates every referenced media file
    /// below it and writes `series.json`. Returns the path of `series.json`.
    ///
    /// # Panics
    /// When ffmpeg is missing or fails.
    pub fn write_to(&self, dir: &Path) -> io::Result<PathBuf> {
        fs::create_dir_all(dir)?;
        write_assets(&self.assets, dir)?;
        write_text(
            dir.join("series.json"),
            serde_json::to_string_pretty(&self.series),
        )
    }
}

fn provider(id: &str) -> ProviderId {
    ProviderId::new(id).expect("a valid provider id")
}

// -------------------------------------------------------------------------------------------------
// The episodes
// -------------------------------------------------------------------------------------------------

const EPISODE_TITLE: &str = "Le téléphone rose";
const EPISODE_IDEA: &str =
    "Mr Lonely découvre que son téléphone rose attire tous les regards au quartier.";

/// Spoken lines, used in turn; the emotion is the second element.
const LINES: [(&str, &str); 4] = [
    (
        "Quoi ? Vous n'avez jamais vu un homme assumer le rose ?",
        "blasé",
    ),
    (
        "Il est surtout en train d'assumer le fauteuil orange.",
        "sarcastique",
    ),
    (
        "Le téléphone sonne depuis vingt minutes, personne ne décroche.",
        "las",
    ),
    (
        "Chut, Bleu. Le silence, c'est mon dernier ami.",
        "mélancolique",
    ),
];

const FRAMINGS: [Framing; 4] = [
    Framing::Medium,
    Framing::CloseUp,
    Framing::Wide,
    Framing::OverShoulder,
];

/// A sample episode of a series, at one pipeline stage, and the media files its takes refer to.
#[derive(Debug, Clone, PartialEq)]
pub struct TestEpisode {
    /// The episode.
    pub episode: Episode,
    /// Every take file (paths relative to the episode folder).
    pub assets: Vec<TestAsset>,
}

impl TestEpisode {
    /// Stage `Idea`: title, idea, tone, the whole cast of `series`, the series' default budget
    /// cap and branding toggles; no script.
    ///
    /// # Panics
    /// When the series has no character.
    pub fn idea(series: &Series) -> Self {
        let cast: Vec<CharacterId> = series.characters.iter().map(|c| c.id).collect();
        assert!(!cast.is_empty(), "the series needs at least one character");
        let budget = series
            .default_budget_cap
            .unwrap_or_else(|| UsdMicros::from_dollars(BUDGET_CAP_DOLLARS));
        let mut episode = Episode::new(series.id, EPISODE_TITLE, EPISODE_IDEA, cast, budget);
        episode.tone = "comique blasé".to_owned();
        episode.edit = EditDecisions::for_series(series);
        Self {
            episode,
            assets: Vec::new(),
        }
    }

    /// Stage `ScriptDraft`: `n_shots` shots in the first set, speakers alternating over the
    /// cast, every third shot silent; a summary and a publication text; no takes.
    ///
    /// # Panics
    /// When `n_shots` is 0.
    pub fn script_draft(series: &Series, n_shots: usize) -> Self {
        assert!(n_shots >= 1, "an episode needs at least one shot");
        let mut me = Self::idea(series);
        let shots = (0..n_shots)
            .map(|index| build_shot(series, &me.episode.cast, index))
            .collect();
        me.episode.script = Some(Script { shots });
        me.episode.summary =
            "Mr Lonely assume son téléphone rose face à une perruche qui n'en rate pas une."
                .to_owned();
        me.episode.publication = Publication {
            caption: "Le rose, c'est une attitude 😎".to_owned(),
            hashtags: vec!["#humour".to_owned(), "#cartoon".to_owned()],
            ai_label_reminder: true,
        };
        me.episode
            .apply(StageAction::ScriptReady)
            .expect("Idea -> ScriptDraft");
        me
    }

    /// Stage `ScriptValidated` with a complete storyboard: every shot has an active key image
    /// (PNG) and, when it has a line, an active voice (MP3 with word timings), whose duration
    /// the shot's planned duration then follows. Ready for `ValidateStoryboard`.
    pub fn storyboard_ready(series: &Series, n_shots: usize) -> Self {
        let mut me = Self::script_draft(series, n_shots);
        me.episode
            .apply(StageAction::ValidateScript)
            .expect("ScriptDraft -> ScriptValidated");
        let mut assets = Vec::new();
        let shots = &mut me
            .episode
            .script
            .as_mut()
            .expect("the draft has a script")
            .shots;
        for (index, shot) in shots.iter_mut().enumerate() {
            let rgb = shade(index);
            push_take(
                shot,
                &mut assets,
                TakeSpec {
                    kind: TakeKind::Keyframe,
                    extension: "png",
                    asset: AssetKind::Png {
                        w: FRAME.0,
                        h: FRAME.1,
                        rgb,
                    },
                    meta: MediaMeta {
                        width: Some(FRAME.0),
                        height: Some(FRAME.1),
                        ..MediaMeta::default()
                    },
                    cost_micros: 150_000,
                },
            );
            if let Some(line) = shot.line.clone() {
                let secs = line.estimated_duration_s().clamp(0.5, 5.0);
                push_take(
                    shot,
                    &mut assets,
                    TakeSpec {
                        kind: TakeKind::Voice,
                        extension: "mp3",
                        asset: AssetKind::Audio { secs },
                        meta: MediaMeta {
                            duration_s: Some(secs),
                            word_timings: Some(word_timings(&line.text, secs)),
                            ..MediaMeta::default()
                        },
                        cost_micros: 20_000,
                    },
                );
                shot.planned_duration_s = secs + Line::LEAD_IN_S + Line::TAIL_S;
            }
        }
        me.assets = assets;
        me
    }

    /// Stage `Assembly`: on top of the storyboard, every shot has an active silent video (MP4)
    /// and, when it speaks on screen, an active lip-sync clip (MP4 with sound) - so
    /// `all_final_videos_ready()` holds.
    pub fn videos_ready(series: &Series, n_shots: usize) -> Self {
        let mut me = Self::storyboard_ready(series, n_shots);
        me.episode
            .apply(StageAction::ValidateStoryboard)
            .expect("ScriptValidated -> StoryboardValidated");
        let mut assets = std::mem::take(&mut me.assets);
        let shots = &mut me
            .episode
            .script
            .as_mut()
            .expect("the draft has a script")
            .shots;
        for shot in shots.iter_mut() {
            let clip = |with_audio| AssetKind::Video {
                secs: CLIP_SECS,
                w: FRAME.0,
                h: FRAME.1,
                with_audio,
            };
            let meta = MediaMeta {
                duration_s: Some(CLIP_SECS),
                width: Some(FRAME.0),
                height: Some(FRAME.1),
                word_timings: None,
            };
            push_take(
                shot,
                &mut assets,
                TakeSpec {
                    kind: TakeKind::Video,
                    extension: "mp4",
                    asset: clip(false),
                    meta: meta.clone(),
                    cost_micros: 500_000,
                },
            );
            if shot.needs_lipsync() {
                push_take(
                    shot,
                    &mut assets,
                    TakeSpec {
                        kind: TakeKind::LipSync,
                        extension: "mp4",
                        asset: clip(true),
                        meta,
                        cost_micros: 70_000,
                    },
                );
            }
        }
        me.assets = assets;
        me.episode
            .apply(StageAction::AllVideosReady)
            .expect("StoryboardValidated -> Assembly");
        me
    }

    /// The `<slug>-<id8>` folder name of the episode (`le-telephone-rose-0193b2c4`).
    pub fn folder_name(&self) -> String {
        tc_store::folder_name(&self.episode.title, &self.episode.id.short())
    }

    /// Makes `dir` a valid episode folder: generates every take file at its
    /// `takes/<shotId>/<kind>-<takeId>.<ext>` path and writes `episode.json`. Returns the path of
    /// `episode.json`.
    ///
    /// # Panics
    /// When ffmpeg is missing or fails.
    pub fn write_to(&self, dir: &Path) -> io::Result<PathBuf> {
        fs::create_dir_all(dir)?;
        write_assets(&self.assets, dir)?;
        write_text(
            dir.join("episode.json"),
            serde_json::to_string_pretty(&self.episode),
        )
    }
}

fn shade(index: usize) -> [u8; 3] {
    let channel = |step: usize| u8::try_from((60 + step * index) % 200 + 40).unwrap_or(128);
    [channel(37), channel(53), channel(71)]
}

fn build_shot(series: &Series, cast: &[CharacterId], index: usize) -> Shot {
    let name_of = |id: CharacterId| {
        series
            .character(id)
            .map_or("Quelqu'un", |character| character.name.as_str())
    };
    let silent = index % 3 == 2;
    let mut shot = if silent {
        let mut shot = Shot::new(
            "Gros plan sur le téléphone rose qui vibre sur le guéridon.",
            Framing::Insert,
        );
        shot.characters_present = vec![cast[0]];
        shot
    } else {
        let speaker = cast[index % cast.len()];
        let (text, emotion) = LINES[index % LINES.len()];
        let mut shot = Shot::new(
            format!(
                "{} dans le salon au rideau jaune, plan {}.",
                name_of(speaker),
                index + 1
            ),
            FRAMINGS[index % FRAMINGS.len()],
        );
        shot.characters_present = vec![speaker];
        let line = Line::new(speaker, text, emotion);
        shot.planned_duration_s = line.estimated_duration_s();
        shot.line = Some(line);
        shot
    };
    if index.is_multiple_of(2) {
        shot.camera_motion = Some("léger travelling avant".to_owned());
    }
    shot.set_id = series.sets.first().map(|set| set.id);
    shot
}

fn word_timings(text: &str, total_secs: f32) -> Vec<WordTiming> {
    let words: Vec<&str> = text.split_whitespace().collect();
    let count = u16::try_from(words.len()).map_or(1.0, f32::from).max(1.0);
    let each = total_secs / count;
    words
        .into_iter()
        .enumerate()
        .map(|(index, word)| {
            let start = f32::from(u16::try_from(index).unwrap_or(u16::MAX)) * each;
            WordTiming {
                word: word.to_owned(),
                start_s: start,
                end_s: start + each,
            }
        })
        .collect()
}

/// What a generated take of a shot looks like.
struct TakeSpec {
    kind: TakeKind,
    extension: &'static str,
    asset: AssetKind,
    meta: MediaMeta,
    cost_micros: i64,
}

/// Adds a generated take to `shot` (and makes it active), and records its file in `assets`.
fn push_take(shot: &mut Shot, assets: &mut Vec<TestAsset>, spec: TakeSpec) {
    let id = TakeId::new();
    let prefix = format!("{:?}", spec.kind).to_lowercase();
    let path = format!("takes/{}/{prefix}-{id}.{}", shot.id, spec.extension);
    let mut take = Take::new(
        spec.kind,
        asset_path(&path),
        TakeOrigin::Generated {
            job_id: JobId::new(),
        },
    );
    take.id = id;
    let provider_id = if spec.kind == TakeKind::Voice {
        "elevenlabs"
    } else {
        "fal"
    };
    take.model = Some(ModelRef::new(
        provider(provider_id),
        format!("test-{prefix}-model"),
    ));
    take.fingerprint =
        Some(Fingerprint::from_hex(format!("{:064x}", id.as_uuid().as_u128())).expect("64 hex"));
    let cost = UsdMicros::new(spec.cost_micros);
    take.cost = TakeCost {
        estimated: cost,
        actual: Some(cost),
    };
    take.media = spec.meta;
    shot.active.set(spec.kind, Some(id));
    shot.takes
        .list_mut(spec.kind)
        .expect("a shot-bound take kind")
        .push(take);
    assets.push(TestAsset::new(&path, spec.asset));
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::path::Path;

    use tc_domain::{
        AssetPath, Capability, Episode, EpisodeStage, MusicOrigin, Series, TakeKind, TakeOrigin,
        UsdMicros, VoiceOrigin,
    };

    use super::*;

    fn referenced_assets(series: &Series) -> BTreeSet<String> {
        let mut paths: Vec<&AssetPath> = series.style.images.iter().collect();
        for character in &series.characters {
            paths.extend(&character.reference_images);
        }
        for set in &series.sets {
            paths.extend(&set.reference_images);
        }
        if let Some(branding) = &series.branding {
            paths.extend(branding.logo.iter().map(|l| &l.image));
            if let Some(intro) = &branding.intro {
                paths.push(&intro.media);
                paths.extend(intro.audio.iter().map(|a| &a.file));
            }
            if let Some(end_card) = &branding.end_card {
                paths.push(&end_card.media);
                paths.extend(end_card.audio.iter().map(|a| &a.file));
            }
            paths.extend(&branding.audio_files);
        }
        paths.extend(series.background_music.iter().map(|m| &m.file));
        paths.into_iter().map(|p| p.as_str().to_owned()).collect()
    }

    fn episode_files(episode: &Episode) -> BTreeSet<String> {
        episode
            .shots()
            .iter()
            .flat_map(|shot| {
                [
                    TakeKind::Voice,
                    TakeKind::Keyframe,
                    TakeKind::Video,
                    TakeKind::LipSync,
                ]
                .into_iter()
                .flat_map(|kind| {
                    shot.takes_of(kind)
                        .iter()
                        .map(|t| t.file.as_str().to_owned())
                })
                .collect::<Vec<_>>()
            })
            .collect()
    }

    fn png_size(path: &Path) -> (u32, u32) {
        let bytes = std::fs::read(path).unwrap();
        assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n", "{}", path.display());
        let word = |at: usize| u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap());
        (word(16), word(20))
    }

    fn is_mp4(path: &Path) -> bool {
        let bytes = std::fs::read(path).unwrap();
        bytes.len() > 12 && &bytes[4..8] == b"ftyp"
    }

    // --- the series ----------------------------------------------------------------------------

    #[test]
    fn mr_lonely_is_a_valid_and_complete_series() {
        let ts = TestSeries::mr_lonely();
        let s = &ts.series;

        assert_eq!(s.validate(), Ok(()));
        assert_eq!(s.name, "Mr Lonely Comedy");
        assert_eq!(s.language.as_str(), "fr-FR");
        assert!(!s.bible.trim().is_empty());
        assert!(!s.style.prompt.is_empty());

        let names: Vec<&str> = s.characters.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["Mr Lonely", "Bleu"]);
        for character in &s.characters {
            let voice = character.voice.as_ref().expect("a voice is assigned");
            assert_eq!(voice.provider.as_str(), "elevenlabs");
            assert_eq!(voice.origin, VoiceOrigin::Library);
            assert!(
                voice.voice_id.starts_with("test-voice-"),
                "{}",
                voice.voice_id
            );
        }
        assert_ne!(
            s.characters[0].voice.as_ref().unwrap().voice_id,
            s.characters[1].voice.as_ref().unwrap().voice_id
        );

        assert_eq!(s.sets.len(), 1);
        assert_eq!(s.sets[0].name, "Salon au rideau jaune");

        let branding = s.branding.as_ref().expect("branding");
        assert!(branding.logo.is_some());
        let intro = branding.intro.as_ref().expect("intro");
        let end_card = branding.end_card.as_ref().expect("end card");
        assert!(intro.audio.is_some() && end_card.audio.is_some());
        assert_eq!(branding.audio_files.len(), 1);

        assert_eq!(s.background_music.len(), 1);
        assert_eq!(
            s.background_music[0].origin,
            MusicOrigin::Imported {
                rights_confirmed: true
            }
        );
    }

    #[test]
    fn the_branding_clips_fit_inside_their_audio_file() {
        let ts = TestSeries::mr_lonely();
        let branding = ts.series.branding.as_ref().unwrap();
        let file = &branding.audio_files[0];
        let secs = ts
            .assets
            .iter()
            .find_map(|a| match a.kind {
                AssetKind::Audio { secs } if &a.path == file => Some(secs),
                _ => None,
            })
            .expect("the audio file is among the assets");
        let clips = [
            branding.intro.as_ref().unwrap().audio.as_ref().unwrap(),
            branding.end_card.as_ref().unwrap().audio.as_ref().unwrap(),
        ];
        for clip in clips {
            assert_eq!(&clip.file, file);
            assert_eq!(clip.validate_with_file_duration(secs), Ok(()), "{clip:?}");
        }
    }

    #[test]
    fn the_declared_assets_are_exactly_the_referenced_ones() {
        let ts = TestSeries::mr_lonely();
        let declared: BTreeSet<String> = ts
            .assets
            .iter()
            .map(|a| a.path.as_str().to_owned())
            .collect();
        assert_eq!(declared, referenced_assets(&ts.series));
        assert_eq!(declared.len(), ts.assets.len(), "no duplicated asset");
    }

    #[test]
    fn two_series_never_share_ids_and_the_folder_name_follows_the_convention() {
        let (a, b) = (TestSeries::mr_lonely(), TestSeries::mr_lonely());
        assert_ne!(a.series.id, b.series.id);
        assert_ne!(a.series.characters[0].id, b.series.characters[0].id);
        assert_eq!(
            a.folder_name(),
            format!("mr-lonely-comedy-{}", a.series.id.short())
        );
    }

    #[test]
    fn write_to_creates_a_series_folder_that_reloads_into_an_equal_series() {
        crate::require_ffmpeg!();
        let ts = TestSeries::mr_lonely();
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("series").join(ts.folder_name());

        let json_path = ts.write_to(&dir).unwrap();

        assert_eq!(json_path, dir.join("series.json"));
        let text = std::fs::read_to_string(&json_path).unwrap();
        assert!(text.starts_with("{\n  \"schemaVersion\": 1,\n"), "{text}");
        assert!(text.ends_with("}\n"));
        assert!(
            !text.contains(root.path().to_str().unwrap()),
            "no absolute path in the JSON"
        );
        let reloaded: Series = serde_json::from_str(&text).unwrap();
        assert_eq!(reloaded, ts.series);
        assert_eq!(reloaded.validate(), Ok(()));

        for relative in referenced_assets(&reloaded) {
            let file = dir.join(&relative);
            let len = std::fs::metadata(&file)
                .unwrap_or_else(|e| panic!("{relative}: {e}"))
                .len();
            assert!(len > 0, "{relative} is empty");
        }
    }

    #[test]
    fn the_written_images_are_real_pngs_large_enough_for_the_import_rules() {
        crate::require_ffmpeg!();
        let ts = TestSeries::mr_lonely();
        let root = tempfile::tempdir().unwrap();
        ts.write_to(root.path()).unwrap();

        let refs = ts
            .series
            .characters
            .iter()
            .flat_map(|c| c.reference_images.iter())
            .chain(
                ts.series
                    .sets
                    .iter()
                    .flat_map(|s| s.reference_images.iter()),
            );
        for image in refs {
            let (w, h) = png_size(&root.path().join(image.as_str()));
            assert!(w >= 256 && h >= 256, "{image}: {w}x{h}");
        }
        let logo = &ts
            .series
            .branding
            .as_ref()
            .unwrap()
            .logo
            .as_ref()
            .unwrap()
            .image;
        assert_eq!(png_size(&root.path().join(logo.as_str())), (256, 256));
        assert!(root.path().join("music/music-01.mp3").is_file());
        assert!(root.path().join("branding/audio-01.mp3").is_file());
    }

    // --- the episodes --------------------------------------------------------------------------

    fn series() -> Series {
        TestSeries::mr_lonely().series
    }

    #[test]
    fn an_idea_episode_has_no_script_and_is_valid() {
        let series = series();
        let ep = TestEpisode::idea(&series).episode;

        assert_eq!(ep.stage, EpisodeStage::Idea);
        assert!(ep.script.is_none());
        assert_eq!(ep.validate_against_series(&series), Ok(()));
        assert_eq!(ep.series_id, series.id);
        assert_eq!(
            ep.cast,
            series.characters.iter().map(|c| c.id).collect::<Vec<_>>()
        );
        assert_eq!(ep.budget_cap, UsdMicros::from_dollars(25));
        assert!(!ep.title.is_empty() && !ep.idea.is_empty() && !ep.tone.is_empty());
        assert!(ep.edit.branding_enabled.logo, "branding follows the series");
    }

    #[test]
    fn a_script_draft_has_n_shots_with_a_mix_of_lines_and_silent_shots() {
        let series = series();
        for n in [1, 2, 3, 6] {
            let te = TestEpisode::script_draft(&series, n);
            let ep = &te.episode;

            assert_eq!(ep.stage, EpisodeStage::ScriptDraft);
            assert_eq!(ep.shots().len(), n);
            assert_eq!(ep.validate_against_series(&series), Ok(()), "n = {n}");
            assert!(!ep.summary.is_empty());
            assert!(te.assets.is_empty(), "a draft has no media");
            for shot in ep.shots() {
                assert!(shot.takes_of(TakeKind::Video).is_empty());
                assert_eq!(shot.set_id, Some(series.sets[0].id));
            }
            assert!(
                ep.shots()[0].needs_lipsync(),
                "the first shot speaks on screen"
            );
            if n >= 3 {
                assert!(ep.shots().iter().any(|s| s.line.is_none()), "a silent shot");
            }
        }
    }

    #[test]
    fn shot_ids_and_speakers_are_consistent() {
        let series = series();
        let ep = TestEpisode::script_draft(&series, 6).episode;
        let ids: BTreeSet<_> = ep.shots().iter().map(|s| s.id).collect();
        assert_eq!(ids.len(), 6);
        let speakers: BTreeSet<_> = ep
            .shots()
            .iter()
            .filter_map(|s| s.line.as_ref())
            .map(|l| l.speaker)
            .collect();
        assert_eq!(speakers.len(), 2, "both characters speak");
        for shot in ep.shots() {
            if let Some(line) = &shot.line {
                assert!(shot.characters_present.contains(&line.speaker));
                assert!(shot.planned_duration_s > 0.0);
            }
        }
    }

    #[test]
    fn a_ready_storyboard_has_active_voice_and_keyframe_takes_and_their_files() {
        let series = series();
        let te = TestEpisode::storyboard_ready(&series, 4);
        let ep = &te.episode;

        assert_eq!(ep.stage, EpisodeStage::ScriptValidated);
        assert_eq!(ep.validate_against_series(&series), Ok(()));
        assert!(ep.allows(Capability::Voice) && ep.allows(Capability::Image));
        assert!(!ep.allows(Capability::Video));
        for shot in ep.shots() {
            let keyframe = shot
                .active_take(TakeKind::Keyframe)
                .expect("an active keyframe");
            assert!(
                keyframe
                    .file
                    .as_str()
                    .starts_with(&format!("takes/{}/keyframe-", shot.id))
            );
            assert_eq!(keyframe.file.extension_lowercase().as_deref(), Some("png"));
            assert!(matches!(keyframe.origin, TakeOrigin::Generated { .. }));
            assert_eq!(
                shot.active_take(TakeKind::Voice).is_some(),
                shot.line.is_some()
            );
            assert!(shot.takes_of(TakeKind::Video).is_empty());
            assert!(shot.takes_of(TakeKind::LipSync).is_empty());
            assert_eq!(shot.stale, tc_domain::StaleFlags::default());
        }
        let voice = ep.shots()[0].active_take(TakeKind::Voice).unwrap();
        assert!(voice.media.duration_s.unwrap() > 0.0);
        assert!(!voice.media.word_timings.as_ref().unwrap().is_empty());
        let declared: BTreeSet<String> = te
            .assets
            .iter()
            .map(|a| a.path.as_str().to_owned())
            .collect();
        assert_eq!(declared, episode_files(ep));
    }

    #[test]
    fn a_videos_ready_episode_is_in_assembly_with_a_final_video_per_shot() {
        let series = series();
        let te = TestEpisode::videos_ready(&series, 4);
        let ep = &te.episode;

        assert_eq!(ep.stage, EpisodeStage::Assembly);
        assert_eq!(ep.validate_against_series(&series), Ok(()));
        assert!(ep.all_final_videos_ready());
        for shot in ep.shots() {
            assert!(shot.active_take(TakeKind::Video).is_some());
            assert_eq!(
                shot.active_take(TakeKind::LipSync).is_some(),
                shot.needs_lipsync()
            );
            assert!(shot.active_final_video().is_some());
        }
        let declared: BTreeSet<String> = te
            .assets
            .iter()
            .map(|a| a.path.as_str().to_owned())
            .collect();
        assert_eq!(declared, episode_files(ep));
        // A spend that adds up: every generated take carries a cost.
        let total: i64 = ep
            .shots()
            .iter()
            .flat_map(|s| {
                [
                    TakeKind::Voice,
                    TakeKind::Keyframe,
                    TakeKind::Video,
                    TakeKind::LipSync,
                ]
                .into_iter()
                .flat_map(|k| {
                    s.takes_of(k)
                        .iter()
                        .map(|t| t.cost.estimated.micros())
                        .collect::<Vec<_>>()
                })
                .collect::<Vec<_>>()
            })
            .sum();
        assert!(total > 0 && total < ep.budget_cap.micros(), "{total}");
    }

    #[test]
    fn the_stages_are_reachable_through_the_state_machine_in_order() {
        let series = series();
        let stages = [
            TestEpisode::idea(&series).episode.stage,
            TestEpisode::script_draft(&series, 2).episode.stage,
            TestEpisode::storyboard_ready(&series, 2).episode.stage,
            TestEpisode::videos_ready(&series, 2).episode.stage,
        ];
        assert!(stages.windows(2).all(|w| w[0] < w[1]), "{stages:?}");
    }

    #[test]
    #[should_panic(expected = "at least one shot")]
    fn zero_shots_is_a_programming_error() {
        let _ = TestEpisode::script_draft(&series(), 0);
    }

    #[test]
    fn write_to_writes_episode_json_and_every_take_file_with_real_media() {
        crate::require_ffmpeg!();
        let series = series();
        let te = TestEpisode::videos_ready(&series, 3);
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join(te.folder_name());

        let json_path = te.write_to(&dir).unwrap();

        assert_eq!(json_path, dir.join("episode.json"));
        let text = std::fs::read_to_string(&json_path).unwrap();
        assert!(text.starts_with("{\n  \"schemaVersion\": 1,\n") && text.ends_with("}\n"));
        let reloaded: Episode = serde_json::from_str(&text).unwrap();
        assert_eq!(reloaded, te.episode);

        for relative in episode_files(&reloaded) {
            let file = dir.join(&relative);
            assert!(
                std::fs::metadata(&file)
                    .unwrap_or_else(|e| panic!("{relative}: {e}"))
                    .len()
                    > 0
            );
            match Path::new(&relative)
                .extension()
                .and_then(|e| e.to_str())
                .unwrap()
            {
                "png" => {
                    png_size(&file);
                }
                "mp4" => assert!(is_mp4(&file), "{relative}"),
                "mp3" => assert!(!is_mp4(&file), "{relative}"),
                other => panic!("unexpected extension {other}"),
            }
        }
        // The folder name follows <slug>-<id8>.
        assert_eq!(
            te.folder_name(),
            format!("le-telephone-rose-{}", te.episode.id.short())
        );
    }

    #[test]
    fn a_storyboard_episode_writes_only_images_and_voices() {
        crate::require_ffmpeg!();
        let series = series();
        let te = TestEpisode::storyboard_ready(&series, 2);
        let dir = tempfile::tempdir().unwrap();
        te.write_to(dir.path()).unwrap();
        let mut extensions = BTreeSet::new();
        for relative in episode_files(&te.episode) {
            assert!(dir.path().join(&relative).is_file());
            extensions.insert(relative.rsplit('.').next().unwrap().to_owned());
        }
        assert_eq!(
            extensions,
            BTreeSet::from(["mp3".to_owned(), "png".to_owned()])
        );
    }
}
