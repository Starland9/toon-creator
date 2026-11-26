//! T037 (engine part): the voices a character can be given beyond the library (US2 scenarios 5
//! and 6: designed from a description, cloned from recordings) and the music of a series
//! (FR-032a: up to 5 imported or generated instrumental tracks). Everything runs against a
//! temporary workspace, a scripted provider (`FakeAdapter`) and an in-memory keychain: nothing is
//! paid (constitution IV). The media are real: `assets/sounds/generic.mp3` (44.4 s) and sine
//! tones made with ffmpeg are copied to a temporary folder first, the way a user imports them.
//! Written before the implementation.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use secrecy::SecretString;
use tc_catalog::EstimateInput;
use tc_domain::{
    AssetPath, Capability, CharacterId, LanguageTag, MediaRef, MusicOrigin, ProviderId, Series,
    SeriesId, UsdMicros, VoiceAssignment, VoiceOrigin, VoiceSettings, now,
};
use tc_engine::pipeline::EpisodeDraft;
use tc_engine::series::NewSeries;
use tc_engine::{AppError, AppErrorKind, CloneConsentInput, Engine, EngineConfig, RecordingSink};
use tc_providers::elevenlabs::{
    DESCRIPTION_MAX_CHARS, DESCRIPTION_MIN_CHARS, MAX_CLONE_SAMPLES_BYTES, PLAN_INSUFFICIENT_CODE,
    SAMPLE_TEXT_MAX_CHARS, SAMPLE_TEXT_MIN_CHARS,
};
use tc_providers::fake::FakeAdapter;
use tc_providers::{
    DesignPreview, GenOutput, GenRequest, MediaPayload, ProviderError, ProviderErrorKind,
    ProviderRegistry, Submission,
};
use tc_secrets::{MemoryStore, SecretStore as _};
use tc_store::SeriesRepo;
use tc_testkit::audit::{secrets_audit, test_keys};
use tc_testkit::media::{AudioFormat, make_audio, make_png};
use tc_testkit::require_ffmpeg;

// ------------------------------------------------------------------------------------ helpers

fn eleven() -> ProviderId {
    ProviderId::new("elevenlabs").unwrap()
}

/// `assets/` of the repository: the real files of the creator.
fn assets_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets")
}

fn violations(error: &AppError) -> Vec<(String, String)> {
    error.params["violations"]
        .as_array()
        .unwrap_or_else(|| panic!("no violations in {error:?}"))
        .iter()
        .map(|v| {
            (
                v["path"].as_str().unwrap().to_owned(),
                v["code"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

fn assert_violation(error: &AppError, path: &str, code: &str) {
    assert_eq!(error.kind, AppErrorKind::Validation, "{error:?}");
    assert!(
        violations(error).contains(&(path.to_owned(), code.to_owned())),
        "expected {path}: {code} in {:?}",
        violations(error)
    );
}

/// Every file below `dir` (relative, sorted): what a refused operation must not change.
fn tree(dir: &Path) -> Vec<String> {
    fn walk(base: &Path, dir: &Path, out: &mut Vec<String>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(base, &path, out);
            } else {
                out.push(
                    path.strip_prefix(base)
                        .unwrap()
                        .to_string_lossy()
                        .replace('\\', "/"),
                );
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, dir, &mut out);
    out.sort();
    out
}

fn preview(id: &str, audio: &[u8], duration_s: Option<f32>) -> DesignPreview {
    DesignPreview {
        generated_voice_id: id.to_owned(),
        audio: audio.to_vec(),
        mime: "audio/mpeg".to_owned(),
        duration_s,
    }
}

/// A description a person could type (between the limits of the provider).
const DESCRIPTION: &str = "Homme de 30 ans, accent camerounais, voix grave et blasée";

/// A preview text of exactly `n` characters, with nothing to trim.
fn text_of(n: usize) -> String {
    let mut text: String = "Bonjour tout le monde. "
        .repeat(n / 23 + 1)
        .chars()
        .take(n - 1)
        .collect();
    text.push('!');
    text
}

fn plan_error() -> ProviderError {
    ProviderError::new(
        ProviderErrorKind::InvalidRequest,
        "the plan of the account does not include this",
    )
    .with_provider_code(PLAN_INSUFFICIENT_CODE)
}

/// An engine over a temporary workspace and a scripted `elevenlabs`, and a folder with the
/// files the user imports.
struct Env {
    engine: Arc<Engine>,
    eleven: Arc<FakeAdapter>,
    secrets: Arc<MemoryStore>,
    tmp: tempfile::TempDir,
}

impl Env {
    async fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let secrets = Arc::new(MemoryStore::new());
        let eleven = Arc::new(FakeAdapter::new(
            eleven(),
            &[Capability::Voice, Capability::Music],
        ));
        let mut registry = ProviderRegistry::new();
        registry.register(eleven.clone());
        registry.register_voice_designer(self::eleven(), eleven.clone());
        registry.register_voice_cloner(self::eleven(), eleven.clone());
        let engine = Engine::open(EngineConfig {
            workspace_dir: tmp.path().join("workspace"),
            secret_store: secrets.clone(),
            registry,
            event_sink: Arc::new(RecordingSink::new()),
            catalog_override: None,
        })
        .await
        .unwrap();
        std::fs::create_dir_all(tmp.path().join("imports")).unwrap();
        Self {
            engine,
            eleven,
            secrets,
            tmp,
        }
    }

    /// The service has a key.
    async fn connected() -> Self {
        let env = Self::new().await;
        env.secrets
            .set(
                "elevenlabs",
                SecretString::from(test_keys().elevenlabs.to_owned()),
            )
            .await
            .unwrap();
        env
    }

    fn imports(&self) -> PathBuf {
        self.tmp.path().join("imports")
    }

    fn workspace(&self) -> PathBuf {
        self.tmp.path().join("workspace")
    }

    fn series_dir(&self, series: SeriesId) -> PathBuf {
        SeriesRepo::new(self.engine.workspace())
            .find(series)
            .unwrap()
            .dir
    }

    /// The real audio file (44.4 s), copied into the imports folder under `name`.
    fn generic_mp3(&self, name: &str) -> PathBuf {
        let copy = self.imports().join(name);
        std::fs::copy(assets_dir().join("sounds/generic.mp3"), &copy).unwrap();
        copy
    }

    /// « Mr Lonely Comedy » with one character, « Mr Lonely ».
    async fn series_with_character(&self) -> (Series, CharacterId) {
        let series = self
            .engine
            .series_create(NewSeries {
                name: "Mr Lonely Comedy".into(),
                language: LanguageTag::default(),
                style_prompt: None,
                bible: None,
            })
            .await
            .unwrap();
        let series = self
            .engine
            .character_create(series.id, "Mr Lonely", "Quinquagénaire blasé.")
            .await
            .unwrap();
        let character = series.characters[0].id;
        (series, character)
    }

    async fn reload(&self, series: SeriesId) -> Series {
        self.engine.series_get(series).await.unwrap()
    }

    /// The voice of the first character, from disk.
    async fn voice(&self, series: SeriesId) -> Option<VoiceAssignment> {
        self.reload(series).await.characters[0].voice.clone()
    }
}

fn price_of_voice(engine: &Engine, chars: u32) -> UsdMicros {
    let model = engine.default_model(Capability::Voice).unwrap();
    tc_catalog::estimate(
        engine.catalog().get(&model).unwrap(),
        &EstimateInput::for_chars(chars),
    )
}

fn price_of_music(engine: &Engine, seconds: f64) -> UsdMicros {
    let model = engine.default_model(Capability::Music).unwrap();
    tc_catalog::estimate(
        engine.catalog().get(&model).unwrap(),
        &EstimateInput::for_seconds(seconds),
    )
}

fn consent(name: &str) -> CloneConsentInput {
    CloneConsentInput {
        person_name: name.to_owned(),
        confirmed: true,
    }
}

// ------------------------------------------------------------------- voice design (scenario 5)

#[tokio::test]
async fn designed_voice_previews_are_saved_for_listening_and_priced() {
    let env = Env::connected().await;
    env.eleven.push_design_previews(Ok(vec![
        preview("gen-1", b"ID3-audio-one", Some(3.2)),
        preview("weird/../id?x", b"ID3-audio-two", None),
        preview("gen-3", b"ID3-audio-three", Some(4.0)),
    ]));

    // The cost is known before anything is generated: the characters of the text that is
    // spoken (1000 when the provider writes it), at the price of the voice model.
    assert_eq!(
        env.engine
            .voice_design_estimate(&eleven(), None)
            .await
            .unwrap(),
        price_of_voice(&env.engine, 1000)
    );
    let text = text_of(150);
    assert_eq!(
        env.engine
            .voice_design_estimate(&eleven(), Some(text.clone()))
            .await
            .unwrap(),
        price_of_voice(&env.engine, 150)
    );
    assert_eq!(env.eleven.design_previews_calls(), 0, "estimating is free");

    let result = env
        .engine
        .voice_design_previews(&eleven(), &format!("  {DESCRIPTION}  "), None)
        .await
        .unwrap();

    assert!(result.cost_estimate > UsdMicros::ZERO);
    assert_eq!(result.cost_estimate, price_of_voice(&env.engine, 1000));
    assert_eq!(result.previews.len(), 3);
    assert_eq!(result.previews[0].generated_voice_id, "gen-1");
    assert_eq!(result.previews[0].duration_s, Some(3.2));
    assert_eq!(result.previews[1].duration_s, None);
    assert_eq!(result.previews[2].generated_voice_id, "gen-3");

    // Each sample is a file of `previews/` the UI can play; an id made of anything is safe.
    for (shown, bytes) in
        result
            .previews
            .iter()
            .zip([&b"ID3-audio-one"[..], b"ID3-audio-two", b"ID3-audio-three"])
    {
        let path = shown.audio_path.as_str();
        assert!(path.starts_with("previews/design-"), "{path}");
        assert!(path.ends_with(".mp3"), "{path}");
        assert!(!path.contains(".."), "{path}");
        assert_eq!(path.matches('/').count(), 1, "{path}");
        assert_eq!(std::fs::read(env.workspace().join(path)).unwrap(), bytes);
    }
    assert_eq!(
        result.previews[0].audio_path.as_str(),
        "previews/design-gen-1.mp3"
    );
    assert_ne!(
        result.previews[1].audio_path, result.previews[2].audio_path,
        "one file each"
    );

    // What the service received: the trimmed description, and no text (it writes one).
    let calls = env.eleven.design_requests();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].description, DESCRIPTION);
    assert_eq!(calls[0].sample_text, None);

    // Not in the ledger (it belongs to no episode), and no key on disk.
    assert_eq!(env.eleven.submit_calls(), 0);
    secrets_audit(env.tmp.path(), &test_keys().all())
        .unwrap_or_else(|findings| panic!("keys found on disk: {findings:?}"));
}

#[tokio::test]
async fn a_written_sample_text_is_sent_and_priced_by_its_length() {
    let env = Env::connected().await;
    env.eleven
        .push_design_previews(Ok(vec![preview("gen-1", b"ID3-a", Some(1.0))]));
    let text = text_of(240);

    let result = env
        .engine
        .voice_design_previews(&eleven(), DESCRIPTION, Some(format!("\n{text}\n")))
        .await
        .unwrap();

    assert_eq!(result.cost_estimate, price_of_voice(&env.engine, 240));
    assert_eq!(
        env.eleven.design_requests()[0].sample_text.as_deref(),
        Some(text.as_str())
    );

    // A blank text means "write one": priced as such, sent as nothing.
    env.eleven
        .push_design_previews(Ok(vec![preview("gen-2", b"ID3-b", None)]));
    let blank = env
        .engine
        .voice_design_previews(&eleven(), DESCRIPTION, Some("   ".into()))
        .await
        .unwrap();
    assert_eq!(blank.cost_estimate, price_of_voice(&env.engine, 1000));
    assert_eq!(env.eleven.design_requests()[1].sample_text, None);
}

#[tokio::test]
async fn a_voice_design_request_is_checked_before_anything_is_paid() {
    let env = Env::connected().await;
    let before = tree(&env.workspace());

    let short = "a".repeat(DESCRIPTION_MIN_CHARS - 1);
    let long = "a".repeat(DESCRIPTION_MAX_CHARS + 1);
    for (description, text, path, code) in [
        (short.as_str(), None, "description", "description.tooShort"),
        ("   ", None, "description", "description.empty"),
        (long.as_str(), None, "description", "description.tooLong"),
        (
            DESCRIPTION,
            Some(text_of(SAMPLE_TEXT_MIN_CHARS - 1)),
            "sampleText",
            "sampleText.tooShort",
        ),
        (
            DESCRIPTION,
            Some(text_of(SAMPLE_TEXT_MAX_CHARS + 1)),
            "sampleText",
            "sampleText.tooLong",
        ),
    ] {
        let error = env
            .engine
            .voice_design_previews(&eleven(), description, text.clone())
            .await
            .unwrap_err();
        assert_violation(&error, path, code);
        let estimate_error = match text {
            Some(text) => env
                .engine
                .voice_design_estimate(&eleven(), Some(text))
                .await
                .unwrap_err(),
            None => continue,
        };
        assert_violation(&estimate_error, path, code);
    }
    // The bounds themselves are fine.
    env.eleven
        .push_design_previews(Ok(vec![preview("g", b"ID3", None)]));
    env.engine
        .voice_design_previews(
            &eleven(),
            &"a".repeat(DESCRIPTION_MIN_CHARS),
            Some(text_of(SAMPLE_TEXT_MIN_CHARS)),
        )
        .await
        .unwrap();
    assert_eq!(env.eleven.design_previews_calls(), 1, "only the valid one");
    assert_ne!(tree(&env.workspace()), before, "the valid one left files");

    // A service with no voice design, then no key: refused as well, nothing sent.
    let error = env
        .engine
        .voice_design_previews(&ProviderId::new("fal").unwrap(), DESCRIPTION, None)
        .await
        .unwrap_err();
    assert_eq!(error.kind, AppErrorKind::Validation);
    assert_eq!(error.i18n_key, "errors.noVoiceDesigner");

    let disconnected = Env::new().await;
    let error = disconnected
        .engine
        .voice_design_previews(&eleven(), DESCRIPTION, None)
        .await
        .unwrap_err();
    assert_eq!(error.kind, AppErrorKind::ProviderNotConnected);
    assert_eq!(disconnected.eleven.design_previews_calls(), 0);
}

#[tokio::test]
async fn a_refused_voice_design_is_reported_with_the_code_of_the_service() {
    let env = Env::connected().await;
    env.eleven.push_design_previews(Err(plan_error()));

    let error = env
        .engine
        .voice_design_previews(&eleven(), DESCRIPTION, None)
        .await
        .unwrap_err();

    assert_eq!(error.kind, AppErrorKind::Provider);
    assert_eq!(error.params["providerCode"], PLAN_INSUFFICIENT_CODE);
    assert!(
        !env.workspace().join("previews").exists()
            || tree(&env.workspace().join("previews")).is_empty(),
        "no sample was kept"
    );
}

#[tokio::test]
async fn keeping_a_designed_voice_saves_it_at_the_service_and_assigns_it() {
    let env = Env::connected().await;
    let (series, character) = env.series_with_character().await;
    env.eleven.push_save_designed(Ok("voice-42".to_owned()));

    let updated = env
        .engine
        .voice_design_save(
            series.id,
            character,
            &eleven(),
            "gen-2",
            "  Mr Lonely (Cameroun)  ",
            DESCRIPTION,
        )
        .await
        .unwrap();

    let expected = VoiceAssignment {
        provider: eleven(),
        voice_id: "voice-42".to_owned(),
        voice_name: "Mr Lonely (Cameroun)".to_owned(),
        origin: VoiceOrigin::Designed {
            description: DESCRIPTION.to_owned(),
        },
        settings: VoiceSettings::default(),
    };
    assert_eq!(updated.characters[0].voice.as_ref(), Some(&expected));
    assert_eq!(
        env.voice(series.id).await.as_ref(),
        Some(&expected),
        "written to series.json"
    );
    let saved = env.eleven.save_requests();
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].generated_voice_id, "gen-2");
    assert_eq!(saved[0].name, "Mr Lonely (Cameroun)");
    assert_eq!(saved[0].description, DESCRIPTION);
}

#[tokio::test]
async fn a_designed_voice_is_not_saved_when_the_request_cannot_succeed() {
    let env = Env::connected().await;
    let (series, character) = env.series_with_character().await;
    let before = std::fs::read(env.series_dir(series.id).join("series.json")).unwrap();

    // The slot of a voice is not spent for a request that is wrong, nor for a missing character.
    let short = "a".repeat(DESCRIPTION_MIN_CHARS - 1);
    let error = env
        .engine
        .voice_design_save(series.id, character, &eleven(), "gen-1", "Voix", &short)
        .await
        .unwrap_err();
    assert_violation(&error, "description", "description.tooShort");
    let error = env
        .engine
        .voice_design_save(series.id, character, &eleven(), "gen-1", "  ", DESCRIPTION)
        .await
        .unwrap_err();
    assert_violation(&error, "voiceName", "voiceName.empty");
    let error = env
        .engine
        .voice_design_save(series.id, character, &eleven(), " ", "Voix", DESCRIPTION)
        .await
        .unwrap_err();
    assert_violation(&error, "generatedVoiceId", "generatedVoiceId.empty");
    let error = env
        .engine
        .voice_design_save(
            series.id,
            CharacterId::new(),
            &eleven(),
            "gen-1",
            "Voix",
            DESCRIPTION,
        )
        .await
        .unwrap_err();
    assert_eq!(error.kind, AppErrorKind::NotFound);
    let error = env
        .engine
        .voice_design_save(
            series.id,
            character,
            &ProviderId::new("fal").unwrap(),
            "gen-1",
            "Voix",
            DESCRIPTION,
        )
        .await
        .unwrap_err();
    assert_eq!(error.i18n_key, "errors.noVoiceDesigner");
    assert_eq!(env.eleven.save_designed_calls(), 0);

    // A refusal of the service (no slot left in the plan): reported, nothing assigned.
    env.eleven.push_save_designed(Err(plan_error()));
    let error = env
        .engine
        .voice_design_save(
            series.id,
            character,
            &eleven(),
            "gen-1",
            "Voix",
            DESCRIPTION,
        )
        .await
        .unwrap_err();
    assert_eq!(error.kind, AppErrorKind::Provider);
    assert_eq!(error.params["providerCode"], PLAN_INSUFFICIENT_CODE);
    assert_eq!(env.eleven.save_designed_calls(), 1);
    assert_eq!(
        std::fs::read(env.series_dir(series.id).join("series.json")).unwrap(),
        before,
        "series.json is untouched"
    );
}

// ------------------------------------------------------------------- voice cloning (scenario 6)

#[tokio::test]
async fn cloning_without_consent_is_refused_before_anything_is_copied_or_sent() {
    let env = Env::connected().await;
    let (series, character) = env.series_with_character().await;
    let sample = env.generic_mp3("sample.mp3");
    let series_dir = env.series_dir(series.id);
    let before = tree(&series_dir);

    for (input, path) in [
        (
            CloneConsentInput {
                person_name: "Papa Rémy".into(),
                confirmed: false,
            },
            "consent.confirmed",
        ),
        (
            CloneConsentInput {
                person_name: "   ".into(),
                confirmed: true,
            },
            "consent.personName",
        ),
        (
            CloneConsentInput {
                person_name: String::new(),
                confirmed: false,
            },
            "consent.confirmed",
        ),
    ] {
        let error = env
            .engine
            .voice_clone(
                series.id,
                character,
                &eleven(),
                "Papa Rémy",
                vec![sample.clone()],
                input,
            )
            .await
            .unwrap_err();
        assert_violation(&error, path, "consent.required");
    }

    assert_eq!(env.eleven.clone_voice_calls(), 0, "nothing was sent");
    assert_eq!(tree(&series_dir), before, "nothing was copied");
    assert!(env.voice(series.id).await.is_none());
}

#[tokio::test]
async fn a_cloned_voice_keeps_the_consent_and_the_copied_samples() {
    require_ffmpeg!();
    let env = Env::connected().await;
    let (series, character) = env.series_with_character().await;
    let first = make_audio(&env.imports(), "rec-a", 6.0, AudioFormat::Mp3);
    let second = make_audio(&env.imports(), "rec-b", 6.0, AudioFormat::Wav);
    env.eleven.push_clone(Ok("cloned-1".to_owned()));

    let before = now();
    let updated = env
        .engine
        .voice_clone(
            series.id,
            character,
            &eleven(),
            "  Papa Rémy  ",
            vec![first.clone(), second.clone()],
            consent("  Rémy Dupont "),
        )
        .await
        .unwrap();
    let after = now();

    let voice = updated.characters[0].voice.clone().expect("a voice");
    assert_eq!(voice.provider, eleven());
    assert_eq!(voice.voice_id, "cloned-1");
    assert_eq!(voice.voice_name, "Papa Rémy");
    assert_eq!(voice.settings, VoiceSettings::default());
    let VoiceOrigin::Cloned { consent: proof } = &voice.origin else {
        panic!("expected a cloned voice: {:?}", voice.origin);
    };
    assert_eq!(proof.person_name, "Rémy Dupont");
    assert!(
        proof.confirmed_at >= before && proof.confirmed_at <= after,
        "stamped when the user confirmed: {}",
        proof.confirmed_at
    );
    let folder = format!("characters/{character}/voice-samples");
    assert_eq!(
        proof.sample_files,
        [
            AssetPath::new(format!("{folder}/sample-01.mp3")).unwrap(),
            AssetPath::new(format!("{folder}/sample-02.wav")).unwrap(),
        ]
    );
    assert_eq!(
        env.voice(series.id).await,
        Some(voice.clone()),
        "written to disk"
    );

    // The recordings of the user are copied into the series; the originals stay where they are.
    let series_dir = env.series_dir(series.id);
    for (stored, original) in proof.sample_files.iter().zip([&first, &second]) {
        assert_eq!(
            std::fs::read(series_dir.join(stored.as_path())).unwrap(),
            std::fs::read(original).unwrap()
        );
    }

    // What the service received is the copy, under the name of the voice, no description of the
    // person.
    let calls = env.eleven.clone_requests();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].name, "Papa Rémy");
    assert_eq!(calls[0].description, None);
    assert_eq!(calls[0].samples.len(), 2);
    for (sent, stored) in calls[0].samples.iter().zip(&proof.sample_files) {
        assert_eq!(sent.path, series_dir.join(stored.as_path()));
        assert!(sent.mime.starts_with("audio/"), "{}", sent.mime);
    }

    // A second cloning keeps the first samples (numbering goes on): nothing is overwritten.
    env.eleven.push_clone(Ok("cloned-2".to_owned()));
    let again = env
        .engine
        .voice_clone(
            series.id,
            character,
            &eleven(),
            "Papa Rémy 2",
            vec![first.clone(), second],
            consent("Rémy Dupont"),
        )
        .await
        .unwrap();
    let VoiceOrigin::Cloned { consent: second } =
        &again.characters[0].voice.as_ref().unwrap().origin
    else {
        panic!("cloned");
    };
    assert_eq!(
        second.sample_files[0].as_str(),
        format!("{folder}/sample-03.mp3")
    );
    assert!(series_dir.join(format!("{folder}/sample-01.mp3")).is_file());

    secrets_audit(env.tmp.path(), &test_keys().all())
        .unwrap_or_else(|findings| panic!("keys found on disk: {findings:?}"));
}

#[tokio::test]
async fn samples_that_are_too_short_too_big_or_not_audio_leave_nothing_behind() {
    require_ffmpeg!();
    let env = Env::connected().await;
    let (series, character) = env.series_with_character().await;
    let series_dir = env.series_dir(series.id);
    let before = tree(&series_dir);

    // 3 s + 4 s: under the 10 s the service needs in total.
    let short_a = make_audio(&env.imports(), "short-a", 3.0, AudioFormat::Mp3);
    let short_b = make_audio(&env.imports(), "short-b", 4.0, AudioFormat::Mp3);
    let error = env
        .engine
        .voice_clone(
            series.id,
            character,
            &eleven(),
            "Papa",
            vec![short_a, short_b],
            consent("Rémy"),
        )
        .await
        .unwrap_err();
    assert_violation(&error, "samples", "samples.tooShort");
    assert_eq!(error.params["violations"][0]["params"]["min"], "10");

    // Too much audio for one call: refused before the copy.
    let big = env.imports().join("big.mp3");
    let file = std::fs::File::create(&big).unwrap();
    {
        use std::io::Write as _;
        (&file).write_all(b"ID3\x04\0\0\0\0\0\0").unwrap();
    }
    file.set_len(MAX_CLONE_SAMPLES_BYTES + 1).unwrap();
    drop(file);
    let error = env
        .engine
        .voice_clone(
            series.id,
            character,
            &eleven(),
            "Papa",
            vec![big],
            consent("Rémy"),
        )
        .await
        .unwrap_err();
    assert_violation(&error, "samples", "samples.tooLarge");

    // A picture among the recordings: the good one that was copied before it is removed again.
    let good = make_audio(&env.imports(), "good", 12.0, AudioFormat::Mp3);
    let picture = make_png(&env.imports(), "not-audio", 64, 64, [10, 20, 30]);
    let error = env
        .engine
        .voice_clone(
            series.id,
            character,
            &eleven(),
            "Papa",
            vec![good.clone(), picture],
            consent("Rémy"),
        )
        .await
        .unwrap_err();
    assert_eq!(error.kind, AppErrorKind::Validation);
    assert_eq!(error.i18n_key, "errors.unsupportedMedia");

    // No sample at all, a name that is blank, a file that does not exist.
    let error = env
        .engine
        .voice_clone(
            series.id,
            character,
            &eleven(),
            "Papa",
            vec![],
            consent("R"),
        )
        .await
        .unwrap_err();
    assert_violation(&error, "samples", "samples.empty");
    let error = env
        .engine
        .voice_clone(
            series.id,
            character,
            &eleven(),
            "  ",
            vec![good.clone()],
            consent("R"),
        )
        .await
        .unwrap_err();
    assert_violation(&error, "voiceName", "voiceName.empty");
    let error = env
        .engine
        .voice_clone(
            series.id,
            character,
            &eleven(),
            "Papa",
            vec![env.imports().join("gone.mp3")],
            consent("R"),
        )
        .await
        .unwrap_err();
    assert_eq!(error.kind, AppErrorKind::NotFound);
    let error = env
        .engine
        .voice_clone(
            series.id,
            CharacterId::new(),
            &eleven(),
            "Papa",
            vec![good],
            consent("R"),
        )
        .await
        .unwrap_err();
    assert_eq!(error.kind, AppErrorKind::NotFound);

    assert_eq!(env.eleven.clone_voice_calls(), 0, "nothing was sent");
    assert_eq!(tree(&series_dir), before, "nothing was left behind");
    assert!(env.voice(series.id).await.is_none());
}

#[tokio::test]
async fn a_plan_without_cloning_is_reported_with_its_code_and_nothing_is_kept() {
    require_ffmpeg!();
    let env = Env::connected().await;
    let (series, character) = env.series_with_character().await;
    let series_dir = env.series_dir(series.id);
    let before = tree(&series_dir);
    let sample = make_audio(&env.imports(), "rec", 12.0, AudioFormat::Mp3);
    env.eleven.push_clone(Err(plan_error()));

    let error = env
        .engine
        .voice_clone(
            series.id,
            character,
            &eleven(),
            "Papa",
            vec![sample],
            consent("Rémy"),
        )
        .await
        .unwrap_err();

    assert_eq!(error.kind, AppErrorKind::Provider);
    assert_eq!(error.params["providerCode"], PLAN_INSUFFICIENT_CODE);
    assert_eq!(env.eleven.clone_voice_calls(), 1);
    assert!(env.voice(series.id).await.is_none(), "no voice assigned");
    assert_eq!(
        tree(&series_dir),
        before,
        "the service refused: the copies are not kept"
    );
}

#[tokio::test]
async fn a_voice_that_needs_verification_is_reported_and_the_samples_are_kept() {
    require_ffmpeg!();
    let env = Env::connected().await;
    let (series, character) = env.series_with_character().await;
    let sample = make_audio(&env.imports(), "rec", 12.0, AudioFormat::Mp3);
    env.eleven.push_clone(Err(ProviderError::new(
        ProviderErrorKind::InvalidRequest,
        "the voice was created but requires verification",
    )
    .with_provider_code("voice_requires_verification")));

    let error = env
        .engine
        .voice_clone(
            series.id,
            character,
            &eleven(),
            "Papa",
            vec![sample],
            consent("Rémy"),
        )
        .await
        .unwrap_err();

    assert_eq!(error.kind, AppErrorKind::Provider);
    assert_eq!(error.params["providerCode"], "voice_requires_verification");
    assert!(env.voice(series.id).await.is_none(), "no voice assigned");
    // The service may hold a voice made from these samples: they stay, for the user to retry
    // or to look into.
    let kept = tree(
        &env.series_dir(series.id)
            .join(format!("characters/{character}")),
    );
    assert_eq!(kept, ["voice-samples/sample-01.mp3"]);
}

#[tokio::test]
async fn cloning_needs_a_connected_service_and_a_cloner() {
    let env = Env::new().await; // no key
    let (series, character) = env.series_with_character().await;
    let sample = env.generic_mp3("sample.mp3");
    let before = tree(&env.series_dir(series.id));

    let error = env
        .engine
        .voice_clone(
            series.id,
            character,
            &eleven(),
            "Papa",
            vec![sample.clone()],
            consent("Rémy"),
        )
        .await
        .unwrap_err();
    assert_eq!(error.kind, AppErrorKind::ProviderNotConnected);
    let error = env
        .engine
        .voice_clone(
            series.id,
            character,
            &ProviderId::new("fal").unwrap(),
            "Papa",
            vec![sample],
            consent("Rémy"),
        )
        .await
        .unwrap_err();
    assert_eq!(error.i18n_key, "errors.noVoiceCloner");
    assert_eq!(env.eleven.clone_voice_calls(), 0);
    assert_eq!(tree(&env.series_dir(series.id)), before);
}

#[tokio::test]
async fn the_character_update_still_cannot_fake_a_designed_or_cloned_voice() {
    // The two flows above are the only way in: a hand-made origin is refused (T033).
    let env = Env::connected().await;
    let (series, character) = env.series_with_character().await;
    let forged = VoiceAssignment {
        provider: eleven(),
        voice_id: "x".into(),
        voice_name: "x".into(),
        origin: VoiceOrigin::Designed {
            description: DESCRIPTION.into(),
        },
        settings: VoiceSettings::default(),
    };
    let error = env
        .engine
        .character_update(
            series.id,
            character,
            tc_engine::series::CharacterPatch {
                voice: Some(Some(forged)),
                ..Default::default()
            },
        )
        .await
        .unwrap_err();
    assert_violation(&error, "characters[0].voice.origin", "origin.notAllowed");
}

// ------------------------------------------------------------------------------ series music

#[tokio::test]
async fn imported_series_music_needs_the_rights_and_is_copied_into_music() {
    let env = Env::new().await;
    let (series, _) = env.series_with_character().await;
    let song = env.generic_mp3("jingle.mp3");
    let series_dir = env.series_dir(series.id);
    let before = tree(&series_dir);

    let error = env
        .engine
        .series_music_import(series.id, &song, "Générique", false)
        .await
        .unwrap_err();
    assert_violation(&error, "rightsConfirmed", "rights.required");
    assert_eq!(tree(&series_dir), before, "nothing was copied");

    let error = env
        .engine
        .series_music_import(series.id, &song, "   ", true)
        .await
        .unwrap_err();
    assert_violation(&error, "title", "title.empty");
    assert_eq!(tree(&series_dir), before);

    let updated = env
        .engine
        .series_music_import(series.id, &song, "  Générique  ", true)
        .await
        .unwrap();

    assert_eq!(updated.background_music.len(), 1);
    let track = &updated.background_music[0];
    assert_eq!(track.file.as_str(), "music/music-01.mp3");
    assert_eq!(track.title, "Générique");
    assert_eq!(
        track.origin,
        MusicOrigin::Imported {
            rights_confirmed: true
        }
    );
    assert_eq!(
        std::fs::read(series_dir.join("music/music-01.mp3")).unwrap(),
        std::fs::read(&song).unwrap()
    );
    assert_eq!(
        env.reload(series.id).await.background_music,
        updated.background_music,
        "written to series.json"
    );
    assert!(song.is_file(), "the original stays where it was");
}

#[tokio::test]
async fn a_series_holds_at_most_five_tracks() {
    let env = Env::new().await;
    let (series, _) = env.series_with_character().await;
    let song = env.generic_mp3("jingle.mp3");
    for n in 1..=5 {
        env.engine
            .series_music_import(series.id, &song, &format!("Musique {n}"), true)
            .await
            .unwrap();
    }
    let music_dir = env.series_dir(series.id).join("music");
    assert_eq!(tree(&music_dir).len(), 5);

    let error = env
        .engine
        .series_music_import(series.id, &song, "Une de trop", true)
        .await
        .unwrap_err();
    assert_violation(&error, "backgroundMusic", "backgroundMusic.tooMany");
    assert_eq!(tree(&music_dir).len(), 5, "the sixth was not copied");
    assert_eq!(env.reload(series.id).await.background_music.len(), 5);

    // Generating is refused the same way, before anything is paid.
    let error = env
        .engine
        .series_music_generate(series.id, "ukulélé joyeux", 30.0, "Ukulélé")
        .await
        .unwrap_err();
    assert_violation(&error, "backgroundMusic", "backgroundMusic.tooMany");
    assert_eq!(env.eleven.submit_calls(), 0);
}

#[tokio::test]
async fn a_file_that_is_not_music_is_refused_and_leaves_nothing() {
    require_ffmpeg!();
    let env = Env::new().await;
    let (series, _) = env.series_with_character().await;
    let series_dir = env.series_dir(series.id);
    let before = tree(&series_dir);
    let picture = make_png(&env.imports(), "cover", 64, 64, [1, 2, 3]);

    let error = env
        .engine
        .series_music_import(series.id, &picture, "Pochette", true)
        .await
        .unwrap_err();
    assert_eq!(error.kind, AppErrorKind::Validation);
    assert_eq!(error.i18n_key, "errors.unsupportedMedia");
    let error = env
        .engine
        .series_music_import(series.id, &env.imports().join("gone.mp3"), "Absent", true)
        .await
        .unwrap_err();
    assert_eq!(error.kind, AppErrorKind::NotFound);
    assert_eq!(tree(&series_dir), before);
}

#[tokio::test]
async fn removing_a_track_deletes_its_file_and_never_touches_the_episodes() {
    let env = Env::new().await;
    let (series, character) = env.series_with_character().await;
    let song = env.generic_mp3("jingle.mp3");
    for title in ["Un", "Deux"] {
        env.engine
            .series_music_import(series.id, &song, title, true)
            .await
            .unwrap();
    }

    // An episode takes a copy of a track when it is created (T041): it does not depend on the
    // file of the series.
    let created = env
        .engine
        .episode_create(
            series.id,
            EpisodeDraft {
                title: "Le téléphone rose".into(),
                idea: "Mr Lonely découvre que son téléphone rose attire les regards.".into(),
                tone: String::new(),
                target_duration: Default::default(),
                cast: vec![character],
            },
        )
        .await
        .unwrap();
    let music = created.episode.edit.music.clone().expect("a series music");
    let MediaRef::Asset { path: copy } = music.media else {
        panic!("a file of the episode");
    };
    let (_, episode_handle) = env
        .engine
        .locate_episode(series.id, created.episode.id)
        .unwrap();
    let copy = episode_handle.dir.join(copy.as_path());
    assert!(copy.is_file());

    let series_dir = env.series_dir(series.id);
    let updated = env.engine.series_music_remove(series.id, 0).await.unwrap();

    assert_eq!(updated.background_music.len(), 1);
    assert_eq!(updated.background_music[0].title, "Deux");
    assert!(!series_dir.join("music/music-01.mp3").exists());
    assert!(series_dir.join("music/music-02.mp3").is_file());
    assert_eq!(
        env.reload(series.id).await.background_music,
        updated.background_music
    );
    assert!(copy.is_file(), "the episode keeps its own copy");

    let error = env
        .engine
        .series_music_remove(series.id, 1)
        .await
        .unwrap_err();
    assert_eq!(error.kind, AppErrorKind::NotFound);
    assert_eq!(env.reload(series.id).await.background_music.len(), 1);

    // Everything can go.
    let updated = env.engine.series_music_remove(series.id, 0).await.unwrap();
    assert!(updated.background_music.is_empty());
    assert!(tree(&series_dir.join("music")).is_empty());
}

#[tokio::test]
async fn generating_series_music_pays_once_and_keeps_an_instrumental_track() {
    let env = Env::connected().await;
    let (series, _) = env.series_with_character().await;
    let audio = b"ID3-generated-music".to_vec();
    env.eleven.push_submit(Ok(Submission::Completed(GenOutput {
        media: vec![MediaPayload::Bytes {
            bytes: audio.clone(),
            mime: "audio/mpeg".to_owned(),
        }],
        ..GenOutput::default()
    })));

    // The cost comes first (constitution III): the catalog price of the default music model.
    let estimate = env.engine.series_music_estimate(30.0).await.unwrap();
    assert_eq!(estimate, price_of_music(&env.engine, 30.0));
    assert!(estimate > UsdMicros::ZERO);
    assert_eq!(env.eleven.submit_calls(), 0, "estimating is free");

    let generated = env
        .engine
        .series_music_generate(series.id, "  ukulélé joyeux et léger  ", 30.0, " Ukulélé ")
        .await
        .unwrap();

    assert_eq!(generated.cost, estimate, "no actual cost reported");
    assert_eq!(generated.series.background_music.len(), 1);
    let track = &generated.series.background_music[0];
    assert_eq!(track.file.as_str(), "music/music-01.mp3");
    assert_eq!(track.title, "Ukulélé");
    assert!(matches!(track.origin, MusicOrigin::Generated { .. }));
    assert_eq!(
        std::fs::read(env.series_dir(series.id).join(track.file.as_path())).unwrap(),
        audio
    );
    assert_eq!(
        env.reload(series.id).await.background_music,
        generated.series.background_music
    );

    // What the service was asked: the model of the catalog, an instrumental of that length.
    let submitted = env.eleven.submitted();
    assert_eq!(submitted.len(), 1);
    let model = env.engine.default_model(Capability::Music).unwrap();
    assert_eq!(
        submitted[0].0,
        format!("{}/{}", model.provider, model.model)
    );
    let GenRequest::Music(request) = &submitted[0].1 else {
        panic!("a music request: {:?}", submitted[0].1);
    };
    assert_eq!(request.prompt, "ukulélé joyeux et léger");
    assert!((request.duration_s - 30.0).abs() < f32::EPSILON);
    assert!(request.instrumental);

    // Not an episode job: nothing in the queue, nothing in the ledger.
    assert_eq!(env.eleven.poll_calls(), 0);
    secrets_audit(env.tmp.path(), &test_keys().all())
        .unwrap_or_else(|findings| panic!("keys found on disk: {findings:?}"));
}

#[tokio::test]
async fn the_reported_cost_of_a_generated_track_wins_over_the_estimate() {
    let env = Env::connected().await;
    let (series, _) = env.series_with_character().await;
    env.eleven.push_submit(Ok(Submission::Completed(GenOutput {
        media: vec![MediaPayload::Bytes {
            bytes: b"ID3-music".to_vec(),
            mime: "audio/mpeg".to_owned(),
        }],
        reported_cost: Some(UsdMicros::new(12_345)),
        ..GenOutput::default()
    })));

    let generated = env
        .engine
        .series_music_generate(series.id, "piano calme", 20.0, "Piano")
        .await
        .unwrap();

    assert_eq!(generated.cost, UsdMicros::new(12_345));
}

#[tokio::test]
async fn a_music_request_is_checked_before_anything_is_paid() {
    let env = Env::connected().await;
    let (series, _) = env.series_with_character().await;
    let series_dir = env.series_dir(series.id);
    let before = tree(&series_dir);
    let model = env.engine.default_model(Capability::Music).unwrap();
    let limits = env.engine.catalog().get(&model).unwrap().limits.clone();
    let (min, max) = (
        limits
            .min_duration_s
            .expect("the catalog bounds the length"),
        limits
            .max_duration_s
            .expect("the catalog bounds the length"),
    );

    for (prompt, duration, title, path, code) in [
        (
            "calme",
            (min - 1.0) as f32,
            "T",
            "durationS",
            "durationS.tooShort",
        ),
        (
            "calme",
            (max + 1.0) as f32,
            "T",
            "durationS",
            "durationS.tooLong",
        ),
        ("calme", 0.0, "T", "durationS", "durationS.invalid"),
        ("calme", f32::NAN, "T", "durationS", "durationS.invalid"),
        ("   ", 30.0, "T", "prompt", "prompt.empty"),
        ("calme", 30.0, "  ", "title", "title.empty"),
    ] {
        let error = env
            .engine
            .series_music_generate(series.id, prompt, duration, title)
            .await
            .unwrap_err();
        assert_violation(&error, path, code);
    }
    let error = env.engine.series_music_estimate(0.5).await.unwrap_err();
    assert_violation(&error, "durationS", "durationS.tooShort");

    assert_eq!(env.eleven.submit_calls(), 0, "nothing was sent");
    assert_eq!(tree(&series_dir), before);
}

#[tokio::test]
async fn a_refused_music_generation_leaves_the_series_as_it_was() {
    let env = Env::connected().await;
    let (series, _) = env.series_with_character().await;
    let series_dir = env.series_dir(series.id);
    let before = tree(&series_dir);

    env.eleven.push_submit(Err(ProviderError::new(
        ProviderErrorKind::NoCredit,
        "no credit left",
    )));
    let error = env
        .engine
        .series_music_generate(series.id, "piano calme", 20.0, "Piano")
        .await
        .unwrap_err();
    assert_eq!(error.kind, AppErrorKind::Provider);
    assert_eq!(error.i18n_key, "errors.provider.noCredit");

    // A model that queues the job instead of answering: not supported here, and not left running.
    env.eleven
        .push_submit(Ok(Submission::Queued(tc_providers::fake::fake_handle(
            "r1",
        ))));
    let error = env
        .engine
        .series_music_generate(series.id, "piano calme", 20.0, "Piano")
        .await
        .unwrap_err();
    assert_eq!(error.kind, AppErrorKind::Validation);
    assert_eq!(error.i18n_key, "errors.musicModelUnsupported");
    assert_eq!(env.eleven.cancel_calls(), 1, "the queued job was cancelled");

    // No key: nothing is sent.
    let disconnected = Env::new().await;
    let (other, _) = disconnected.series_with_character().await;
    let error = disconnected
        .engine
        .series_music_generate(other.id, "piano calme", 20.0, "Piano")
        .await
        .unwrap_err();
    assert_eq!(error.kind, AppErrorKind::ProviderNotConnected);
    assert_eq!(disconnected.eleven.submit_calls(), 0);

    assert_eq!(tree(&series_dir), before);
    assert!(env.reload(series.id).await.background_music.is_empty());
}
