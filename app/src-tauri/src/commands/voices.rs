//! Voices of a character created from a description or cloned, and the background music of a
//! series (US2 scenarios 5 and 6, FR-008d, FR-032a; contracts/tauri-commands.md « Séries,
//! personnages, décors »).
//!
//! The commands are one-liners over plain functions that take the [`Engine`], so that the logic is
//! tested without a window (`cargo test -p toon-creator-app`). Every write returns the whole
//! [`Series`] after the change: the UI replaces its copy.
//!
//! **Money.** Nothing here is queued as an episode job (a voice or a music of a series belongs to
//! no episode: no cap, no ledger row). What replaces the cap is the estimate the UI shows first:
//! [`voice_design_estimate`] before [`voice_design_previews`], [`series_music_estimate`] before
//! [`series_music_generate`]. Both paid calls answer directly and are never retried.
//!
//! **Files.** An import takes the **absolute paths** the native file dialog gave to the UI
//! (`String`s: IPC carries nothing else); the engine copies the files into the series. The audio
//! of the samples proposed by a voice design is under `previews/` of the workspace, ready to be
//! given to the media server. [`audio_files_durations`] measures files the user has just chosen
//! (nothing is imported), so that the screen lists the recordings of a voice to clone with their
//! length.
//!
//! **Errors.** The refusal of a service reaches the UI with `params.providerCode`
//! (`plan_insufficient`, `voice_requires_verification`): the screens tell the user what to do
//! about it.
//!
//! **Deviation from the contract.** `series_music_generate` answers with the series and the cost
//! (`GeneratedMusic`), not with a job: the track is made by a direct call (see
//! `tc_engine::series_music`).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use specta::Type;
use specta_typescript::Number;
use tauri::State;
use tc_domain::{AssetPath, CharacterId, ProviderId, Series, SeriesId, UsdMicros};
use tc_engine::{AppError, Engine};
use tc_render::probe;

use crate::commands::series::Seconds;
use crate::error::CommandError;
use crate::state::Shell;

// ------------------------------------------------------------------------------------ mirrors

/// One voice proposed by `voice_design_previews`. In TypeScript it is `DesignedPreview`.
#[derive(Debug, Clone, PartialEq, Serialize, Type)]
#[serde(rename = "DesignedPreview", rename_all = "camelCase")]
pub struct DesignedPreviewDto {
    /// What to give to `voice_design_save` to keep this voice.
    pub generated_voice_id: String,
    /// The sample to listen to, relative to the workspace (`previews/design-<id>.mp3`).
    pub audio_path: AssetPath,
    /// Its length, in seconds, when known.
    #[specta(type = Option<Number>)]
    pub duration_s: Option<f32>,
}

impl From<tc_engine::DesignedPreview> for DesignedPreviewDto {
    fn from(preview: tc_engine::DesignedPreview) -> Self {
        let tc_engine::DesignedPreview {
            generated_voice_id,
            audio_path,
            duration_s,
        } = preview;
        Self {
            generated_voice_id,
            audio_path,
            duration_s,
        }
    }
}

/// The samples of `voice_design_previews` and what they cost. In TypeScript it is
/// `VoiceDesignPreviews`.
#[derive(Debug, Clone, PartialEq, Serialize, Type)]
#[serde(rename = "VoiceDesignPreviews", rename_all = "camelCase")]
pub struct VoiceDesignPreviewsDto {
    /// The voices proposed (three in practice).
    pub previews: Vec<DesignedPreviewDto>,
    /// The price of this call, from the catalog.
    pub cost_estimate: UsdMicros,
}

impl From<tc_engine::VoiceDesignPreviews> for VoiceDesignPreviewsDto {
    fn from(previews: tc_engine::VoiceDesignPreviews) -> Self {
        let tc_engine::VoiceDesignPreviews {
            previews,
            cost_estimate,
        } = previews;
        Self {
            previews: previews.into_iter().map(Into::into).collect(),
            cost_estimate,
        }
    }
}

/// The sentence the user confirms before a voice is cloned. In TypeScript it is
/// `CloneConsentInput`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Type)]
#[serde(rename = "CloneConsentInput", rename_all = "camelCase")]
pub struct CloneConsentDto {
    /// Whose voice is recorded.
    pub person_name: String,
    /// « I have the agreement of the person recorded » was ticked.
    pub confirmed: bool,
}

impl From<CloneConsentDto> for tc_engine::CloneConsentInput {
    fn from(consent: CloneConsentDto) -> Self {
        let CloneConsentDto {
            person_name,
            confirmed,
        } = consent;
        Self {
            person_name,
            confirmed,
        }
    }
}

/// What `series_music_generate` returns. In TypeScript it is `GeneratedMusic`.
#[derive(Debug, Clone, PartialEq, Serialize, Type)]
#[serde(rename = "GeneratedMusic", rename_all = "camelCase")]
pub struct GeneratedMusicDto {
    /// The series, with the new track last.
    pub series: Series,
    /// What this call cost: the cost reported by the provider, else the estimate.
    pub cost: UsdMicros,
}

impl From<tc_engine::GeneratedMusic> for GeneratedMusicDto {
    fn from(generated: tc_engine::GeneratedMusic) -> Self {
        let tc_engine::GeneratedMusic { series, cost } = generated;
        Self { series, cost }
    }
}

// ------------------------------------------------------------------------------ voice design

/// What designing the voices of `description` will cost (free to ask). Show it before
/// `voice_design_previews`. `sampleText` is what the voices say (100 to 1000 characters); `null`
/// or blank, the service writes one and the price is the one of the longest text.
#[tauri::command]
#[specta::specta]
pub async fn voice_design_estimate(
    shell: State<'_, Shell>,
    provider_id: ProviderId,
    sample_text: Option<String>,
) -> Result<UsdMicros, CommandError> {
    let engine = shell.engine()?;
    Ok(estimate_voice_design(&engine, &provider_id, sample_text).await?)
}

/// The voices a voice service proposes for a description (20 to 1000 characters), each with a
/// sample saved under `previews/` to listen to (paid: the estimate is `costEstimate`, shown
/// before). Never retried. `Provider` errors carry `params.providerCode`: `plan_insufficient`
/// when the plan of the user does not include the feature.
#[tauri::command]
#[specta::specta]
pub async fn voice_design_previews(
    shell: State<'_, Shell>,
    provider_id: ProviderId,
    description: String,
    sample_text: Option<String>,
) -> Result<VoiceDesignPreviewsDto, CommandError> {
    let engine = shell.engine()?;
    Ok(design_voice_previews(&engine, &provider_id, &description, sample_text).await?)
}

/// Keeps one of the proposed voices under a name (it takes a voice slot of the plan of the user)
/// and gives it to the character.
#[tauri::command]
#[specta::specta]
pub async fn voice_design_save(
    shell: State<'_, Shell>,
    series_id: SeriesId,
    character_id: CharacterId,
    provider_id: ProviderId,
    generated_voice_id: String,
    voice_name: String,
    description: String,
) -> Result<Series, CommandError> {
    let engine = shell.engine()?;
    Ok(save_designed_voice(
        &engine,
        series_id,
        character_id,
        &provider_id,
        &generated_voice_id,
        &voice_name,
        &description,
    )
    .await?)
}

/// The logic of [`voice_design_estimate`].
///
/// # Errors
///
/// See [`Engine::voice_design_estimate`].
pub async fn estimate_voice_design(
    engine: &Engine,
    provider: &ProviderId,
    sample_text: Option<String>,
) -> Result<UsdMicros, AppError> {
    engine.voice_design_estimate(provider, sample_text).await
}

/// The logic of [`voice_design_previews`].
///
/// # Errors
///
/// See [`Engine::voice_design_previews`].
pub async fn design_voice_previews(
    engine: &Engine,
    provider: &ProviderId,
    description: &str,
    sample_text: Option<String>,
) -> Result<VoiceDesignPreviewsDto, AppError> {
    engine
        .voice_design_previews(provider, description, sample_text)
        .await
        .map(Into::into)
}

/// The logic of [`voice_design_save`].
///
/// # Errors
///
/// See [`Engine::voice_design_save`].
pub async fn save_designed_voice(
    engine: &Engine,
    series_id: SeriesId,
    character_id: CharacterId,
    provider: &ProviderId,
    generated_voice_id: &str,
    voice_name: &str,
    description: &str,
) -> Result<Series, AppError> {
    engine
        .voice_design_save(
            series_id,
            character_id,
            provider,
            generated_voice_id,
            voice_name,
            description,
        )
        .await
}

// ------------------------------------------------------------------------------ voice cloning

/// Creates a voice from recordings of a person (at least 10 s in total, MP3, WAV or M4A) and gives
/// it to the character. Refused with a `Validation` error (`consent.required`) unless the user
/// confirmed that the person agreed; the recordings are copied into the series with the proof.
/// `Provider` errors carry `params.providerCode`: `plan_insufficient`,
/// `voice_requires_verification`.
#[tauri::command]
#[specta::specta]
pub async fn voice_clone(
    shell: State<'_, Shell>,
    series_id: SeriesId,
    character_id: CharacterId,
    provider_id: ProviderId,
    voice_name: String,
    sample_paths: Vec<String>,
    consent: CloneConsentDto,
) -> Result<Series, CommandError> {
    let engine = shell.engine()?;
    Ok(clone_voice(
        &engine,
        series_id,
        character_id,
        &provider_id,
        &voice_name,
        sample_paths,
        consent,
    )
    .await?)
}

/// The length, in seconds, of audio files the user has just chosen (free, nothing is imported):
/// one answer per path, in order. A file that cannot be read, or has no sound, has `null`: the
/// engine refuses it when it is imported. Without ffmpeg every answer is `null`.
#[tauri::command]
#[specta::specta]
pub async fn audio_files_durations(
    shell: State<'_, Shell>,
    paths: Vec<String>,
) -> Result<Vec<Option<Seconds>>, CommandError> {
    let engine = shell.engine()?;
    Ok(probe_audio_durations(&engine, paths).await)
}

/// The logic of [`audio_files_durations`].
pub async fn probe_audio_durations(engine: &Engine, paths: Vec<String>) -> Vec<Option<Seconds>> {
    let Ok(tools) = engine.require_ffmpeg() else {
        return vec![None; paths.len()];
    };
    let mut durations = Vec::with_capacity(paths.len());
    for path in &paths {
        let info = probe::probe(&tools, Path::new(path)).await.ok();
        durations.push(
            info.filter(|info| info.has_audio)
                .and_then(|info| info.meta.duration_s)
                .map(Seconds),
        );
    }
    durations
}

/// The logic of [`voice_clone`].
///
/// # Errors
///
/// See [`Engine::voice_clone`].
pub async fn clone_voice(
    engine: &Engine,
    series_id: SeriesId,
    character_id: CharacterId,
    provider: &ProviderId,
    voice_name: &str,
    sample_paths: Vec<String>,
    consent: CloneConsentDto,
) -> Result<Series, AppError> {
    let samples = sample_paths.into_iter().map(PathBuf::from).collect();
    engine
        .voice_clone(
            series_id,
            character_id,
            provider,
            voice_name,
            samples,
            consent.into(),
        )
        .await
}

// ----------------------------------------------------------------------------- series music

/// Adds a music file (MP3, WAV or M4A) of the user to the series (at most 5). Refused with a
/// `Validation` error (`rights.required`) unless the user confirmed that they have the rights.
#[tauri::command]
#[specta::specta]
pub async fn series_music_import(
    shell: State<'_, Shell>,
    series_id: SeriesId,
    path: String,
    title: String,
    rights_confirmed: bool,
) -> Result<Series, CommandError> {
    let engine = shell.engine()?;
    Ok(import_series_music(&engine, series_id, &path, &title, rights_confirmed).await?)
}

/// Forgets the music `index` (from 0) of the series and deletes its file. The episodes that took
/// it keep their own copy.
#[tauri::command]
#[specta::specta]
pub async fn series_music_remove(
    shell: State<'_, Shell>,
    series_id: SeriesId,
    index: u32,
) -> Result<Series, CommandError> {
    let engine = shell.engine()?;
    Ok(remove_series_music(&engine, series_id, index).await?)
}

/// What generating a music of `durationS` seconds will cost (free to ask). Show it before
/// `series_music_generate`.
#[tauri::command]
#[specta::specta]
pub async fn series_music_estimate(
    shell: State<'_, Shell>,
    duration_s: f32,
) -> Result<UsdMicros, CommandError> {
    let engine = shell.engine()?;
    Ok(estimate_series_music(&engine, duration_s).await?)
}

/// Generates an instrumental music from a description (paid: the estimate is shown before, the
/// call is never retried) and adds it to the series (at most 5).
#[tauri::command]
#[specta::specta]
pub async fn series_music_generate(
    shell: State<'_, Shell>,
    series_id: SeriesId,
    prompt: String,
    duration_s: f32,
    title: String,
) -> Result<GeneratedMusicDto, CommandError> {
    let engine = shell.engine()?;
    Ok(generate_series_music(&engine, series_id, &prompt, duration_s, &title).await?)
}

/// The logic of [`series_music_import`].
///
/// # Errors
///
/// See [`Engine::series_music_import`].
pub async fn import_series_music(
    engine: &Engine,
    series_id: SeriesId,
    path: &str,
    title: &str,
    rights_confirmed: bool,
) -> Result<Series, AppError> {
    engine
        .series_music_import(series_id, Path::new(path), title, rights_confirmed)
        .await
}

/// The logic of [`series_music_remove`].
///
/// # Errors
///
/// See [`Engine::series_music_remove`].
pub async fn remove_series_music(
    engine: &Engine,
    series_id: SeriesId,
    index: u32,
) -> Result<Series, AppError> {
    // A `u32` always fits a `usize` on the platforms of the application.
    let index = usize::try_from(index).unwrap_or(usize::MAX);
    engine.series_music_remove(series_id, index).await
}

/// The logic of [`series_music_estimate`].
///
/// # Errors
///
/// See [`Engine::series_music_estimate`].
pub async fn estimate_series_music(
    engine: &Engine,
    duration_s: f32,
) -> Result<UsdMicros, AppError> {
    engine.series_music_estimate(duration_s).await
}

/// The logic of [`series_music_generate`].
///
/// # Errors
///
/// See [`Engine::series_music_generate`].
pub async fn generate_series_music(
    engine: &Engine,
    series_id: SeriesId,
    prompt: &str,
    duration_s: f32,
    title: &str,
) -> Result<GeneratedMusicDto, AppError> {
    engine
        .series_music_generate(series_id, prompt, duration_s, title)
        .await
        .map(Into::into)
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::sync::Arc;

    use secrecy::SecretString;
    use serde_json::{Value, json};
    use tc_domain::{
        Capability, CharacterId, LanguageTag, MusicOrigin, ProviderId, Series, VoiceOrigin,
    };
    use tc_engine::{AppError, AppErrorKind, Engine, EngineConfig, NullSink};
    use tc_providers::elevenlabs::PLAN_INSUFFICIENT_CODE;
    use tc_providers::fake::FakeAdapter;
    use tc_providers::{
        DesignPreview, GenOutput, MediaPayload, ProviderError, ProviderErrorKind, ProviderRegistry,
        Submission,
    };
    use tc_secrets::{MemoryStore, SecretStore as _};
    use tc_testkit::audit::{secrets_audit, test_keys};
    use tc_testkit::media::{AudioFormat, make_audio};
    use tc_testkit::require_ffmpeg;

    use super::*;
    use crate::commands::series::{create_character, create_series, get_series_folder};
    use crate::error::CommandError;

    const DESCRIPTION: &str = "Homme, 30 ans, accent camerounais, voix grave et blasée, débit lent";

    fn eleven() -> ProviderId {
        ProviderId::new("elevenlabs").expect("provider id")
    }

    /// The real jingle of the creator (44.4 s): a file a user can import as a music.
    fn generic_mp3() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/sounds/generic.mp3")
    }

    fn preview(id: &str) -> DesignPreview {
        DesignPreview {
            generated_voice_id: id.to_owned(),
            audio: b"ID3-sample".to_vec(),
            mime: "audio/mpeg".to_owned(),
            duration_s: Some(3.5),
        }
    }

    fn provider_error(code: &str) -> ProviderError {
        ProviderError::new(ProviderErrorKind::InvalidRequest, "the service said no")
            .with_provider_code(code)
    }

    /// An engine over a temporary workspace, a scripted `elevenlabs` and an in-memory keychain.
    struct Env {
        engine: Arc<Engine>,
        eleven: Arc<FakeAdapter>,
        tmp: tempfile::TempDir,
    }

    impl Env {
        async fn new() -> Self {
            let tmp = tempfile::tempdir().expect("temp dir");
            let secrets = Arc::new(MemoryStore::new());
            secrets
                .set(
                    "elevenlabs",
                    SecretString::from(test_keys().elevenlabs.to_owned()),
                )
                .await
                .expect("store the key");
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
                secret_store: secrets,
                registry,
                event_sink: Arc::new(NullSink),
                catalog_override: None,
            })
            .await
            .expect("engine");
            std::fs::create_dir_all(tmp.path().join("imports")).expect("imports");
            Self {
                engine,
                eleven,
                tmp,
            }
        }

        fn imports(&self) -> PathBuf {
            self.tmp.path().join("imports")
        }

        /// A series with one character.
        async fn series_with_character(&self) -> (Series, CharacterId) {
            let series = create_series(
                &self.engine,
                "Mr Lonely Comedy".to_owned(),
                LanguageTag::default(),
                None,
                None,
            )
            .await
            .expect("series");
            let series = create_character(
                &self.engine,
                series.id,
                "Mr Lonely".to_owned(),
                "Quinquagénaire blasé.".to_owned(),
            )
            .await
            .expect("character");
            let character = series.characters[0].id;
            (series, character)
        }

        async fn series_dir(&self, series: &Series) -> PathBuf {
            let folder = get_series_folder(&self.engine, series.id)
                .await
                .expect("folder");
            self.tmp.path().join("workspace").join(folder)
        }
    }

    fn violations(error: &AppError) -> Vec<(String, String)> {
        error.params["violations"]
            .as_array()
            .unwrap_or_else(|| panic!("no violations in {error:?}"))
            .iter()
            .map(|v| {
                (
                    v["path"].as_str().expect("path").to_owned(),
                    v["code"].as_str().expect("code").to_owned(),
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

    fn wire<T: serde::Serialize>(value: &T) -> Value {
        serde_json::to_value(value).expect("serialize")
    }

    fn consent(name: &str, confirmed: bool) -> CloneConsentDto {
        CloneConsentDto {
            person_name: name.to_owned(),
            confirmed,
        }
    }

    // ------------------------------------------------------------------------ voice design

    #[tokio::test]
    async fn the_cost_of_a_voice_design_is_known_for_free_before_it_is_paid() {
        let env = Env::new().await;

        let automatic = estimate_voice_design(&env.engine, &eleven(), None)
            .await
            .expect("estimate");
        let written = estimate_voice_design(&env.engine, &eleven(), Some("x".repeat(200)))
            .await
            .expect("estimate");

        assert!(
            automatic.micros() > 0,
            "the service is paid by the character"
        );
        assert!(written < automatic, "a shorter text costs less");
        assert_eq!(env.eleven.design_previews_calls(), 0, "estimating is free");

        let error = estimate_voice_design(&env.engine, &eleven(), Some("trop court".to_owned()))
            .await
            .unwrap_err();
        assert_violation(&error, "sampleText", "sampleText.tooShort");
    }

    #[tokio::test]
    async fn the_voices_proposed_come_back_as_files_to_play_with_their_cost() {
        let env = Env::new().await;
        env.eleven
            .push_design_previews(Ok(vec![preview("gen-1"), preview("gen-2")]));
        let estimate = estimate_voice_design(&env.engine, &eleven(), None)
            .await
            .expect("estimate");

        let proposed = design_voice_previews(&env.engine, &eleven(), DESCRIPTION, None)
            .await
            .expect("previews");

        // The wire format the screen reads (`VoiceDesignPreviews` in `bindings.ts`).
        let json = wire(&proposed);
        assert_eq!(json["costEstimate"], estimate.micros());
        let previews = json["previews"].as_array().expect("previews");
        assert_eq!(previews.len(), 2);
        assert_eq!(previews[0]["generatedVoiceId"], "gen-1");
        assert_eq!(previews[0]["audioPath"], "previews/design-gen-1.mp3");
        assert_eq!(previews[0]["durationS"], 3.5);
        let file = env.tmp.path().join("workspace/previews/design-gen-2.mp3");
        assert_eq!(std::fs::read(file).expect("sample"), b"ID3-sample");
    }

    #[tokio::test]
    async fn a_description_that_is_too_short_never_reaches_the_service() {
        let env = Env::new().await;

        let error = design_voice_previews(&env.engine, &eleven(), "voix grave", None)
            .await
            .unwrap_err();

        assert_violation(&error, "description", "description.tooShort");
        assert_eq!(env.eleven.design_previews_calls(), 0);
    }

    #[tokio::test]
    async fn a_plan_without_voice_design_reaches_the_screen_with_the_code_of_the_service() {
        let env = Env::new().await;
        env.eleven
            .push_design_previews(Err(provider_error(PLAN_INSUFFICIENT_CODE)));

        let error = design_voice_previews(&env.engine, &eleven(), DESCRIPTION, None)
            .await
            .unwrap_err();

        // What the screen receives: the code that tells « your subscription » from « a failure ».
        let json = wire(&CommandError::from(error));
        assert_eq!(json["kind"], "Provider");
        assert_eq!(json["params"]["providerCode"], "plan_insufficient");
    }

    #[tokio::test]
    async fn keeping_a_designed_voice_returns_the_series_with_it() {
        let env = Env::new().await;
        let (series, character) = env.series_with_character().await;
        env.eleven.push_save_designed(Ok("voice-42".to_owned()));

        let updated = save_designed_voice(
            &env.engine,
            series.id,
            character,
            &eleven(),
            "gen-2",
            "Mr Lonely (Cameroun)",
            DESCRIPTION,
        )
        .await
        .expect("saved");

        let voice = updated.characters[0].voice.as_ref().expect("a voice");
        assert_eq!(voice.voice_id, "voice-42");
        assert_eq!(voice.voice_name, "Mr Lonely (Cameroun)");
        assert_eq!(
            voice.origin,
            VoiceOrigin::Designed {
                description: DESCRIPTION.to_owned()
            }
        );
        assert_eq!(env.eleven.save_requests().len(), 1);
    }

    // ----------------------------------------------------------------------- voice cloning

    #[tokio::test]
    async fn cloning_without_the_consent_is_refused_and_nothing_is_sent() {
        let env = Env::new().await;
        let (series, character) = env.series_with_character().await;

        let error = clone_voice(
            &env.engine,
            series.id,
            character,
            &eleven(),
            "Papa",
            vec!["/nowhere/rec.mp3".to_owned()],
            consent("Rémy Dupont", false),
        )
        .await
        .unwrap_err();

        assert_violation(&error, "consent.confirmed", "consent.required");
        assert_eq!(env.eleven.clone_voice_calls(), 0);
        let nameless = clone_voice(
            &env.engine,
            series.id,
            character,
            &eleven(),
            "Papa",
            vec!["/nowhere/rec.mp3".to_owned()],
            consent("  ", true),
        )
        .await
        .unwrap_err();
        assert_violation(&nameless, "consent.personName", "consent.required");
    }

    #[tokio::test]
    async fn a_cloned_voice_keeps_the_consent_and_the_copied_recordings() {
        require_ffmpeg!();
        let env = Env::new().await;
        let (series, character) = env.series_with_character().await;
        let first = make_audio(&env.imports(), "rec-a", 6.0, AudioFormat::Mp3);
        let second = make_audio(&env.imports(), "rec-b", 6.0, AudioFormat::Wav);
        env.eleven.push_clone(Ok("cloned-1".to_owned()));

        let updated = clone_voice(
            &env.engine,
            series.id,
            character,
            &eleven(),
            "Papa Rémy",
            vec![
                first.to_string_lossy().into_owned(),
                second.to_string_lossy().into_owned(),
            ],
            consent("Rémy Dupont", true),
        )
        .await
        .expect("cloned");

        let voice = updated.characters[0].voice.as_ref().expect("a voice");
        assert_eq!(voice.voice_id, "cloned-1");
        let VoiceOrigin::Cloned { consent: proof } = &voice.origin else {
            panic!("expected a cloned voice: {:?}", voice.origin);
        };
        assert_eq!(proof.person_name, "Rémy Dupont");
        assert_eq!(proof.sample_files.len(), 2);
        let series_dir = env.series_dir(&series).await;
        for stored in &proof.sample_files {
            assert!(series_dir.join(stored.as_path()).is_file(), "{stored}");
        }
        secrets_audit(env.tmp.path(), &test_keys().all())
            .unwrap_or_else(|findings| panic!("keys found on disk: {findings:?}"));
    }

    #[tokio::test]
    async fn a_voice_to_verify_reaches_the_screen_with_the_code_of_the_service() {
        require_ffmpeg!();
        let env = Env::new().await;
        let (series, character) = env.series_with_character().await;
        let sample = make_audio(&env.imports(), "rec", 12.0, AudioFormat::Mp3);
        env.eleven
            .push_clone(Err(provider_error("voice_requires_verification")));

        let error = clone_voice(
            &env.engine,
            series.id,
            character,
            &eleven(),
            "Papa",
            vec![sample.to_string_lossy().into_owned()],
            consent("Rémy", true),
        )
        .await
        .unwrap_err();

        let json = wire(&CommandError::from(error));
        assert_eq!(
            json["params"]["providerCode"],
            "voice_requires_verification"
        );
    }

    // ------------------------------------------------------------------------ series music

    #[tokio::test]
    async fn an_imported_music_needs_the_rights_and_can_be_removed() {
        let env = Env::new().await;
        let (series, _) = env.series_with_character().await;
        let song = generic_mp3().to_string_lossy().into_owned();

        let error = import_series_music(&env.engine, series.id, &song, "Générique", false)
            .await
            .unwrap_err();
        assert_violation(&error, "rightsConfirmed", "rights.required");

        let imported = import_series_music(&env.engine, series.id, &song, "Générique", true)
            .await
            .expect("imported");
        assert_eq!(imported.background_music.len(), 1);
        assert_eq!(imported.background_music[0].title, "Générique");
        assert!(matches!(
            imported.background_music[0].origin,
            MusicOrigin::Imported {
                rights_confirmed: true
            }
        ));
        let file = env
            .series_dir(&series)
            .await
            .join(imported.background_music[0].file.as_path());
        assert!(file.is_file());

        let missing = remove_series_music(&env.engine, series.id, 3)
            .await
            .unwrap_err();
        assert_eq!(missing.kind, AppErrorKind::NotFound);
        let emptied = remove_series_music(&env.engine, series.id, 0)
            .await
            .expect("removed");
        assert!(emptied.background_music.is_empty());
        assert!(!file.exists(), "the file goes with the track");
    }

    #[tokio::test]
    async fn a_series_holds_at_most_five_musics() {
        let env = Env::new().await;
        let (series, _) = env.series_with_character().await;
        let song = generic_mp3().to_string_lossy().into_owned();
        for n in 1..=5 {
            import_series_music(&env.engine, series.id, &song, &format!("Musique {n}"), true)
                .await
                .expect("imported");
        }

        let error = import_series_music(&env.engine, series.id, &song, "Une de trop", true)
            .await
            .unwrap_err();

        assert_violation(&error, "backgroundMusic", "backgroundMusic.tooMany");
    }

    #[tokio::test]
    async fn a_generated_music_shows_its_cost_first_then_joins_the_series() {
        let env = Env::new().await;
        let (series, _) = env.series_with_character().await;
        env.eleven.push_submit(Ok(Submission::Completed(GenOutput {
            media: vec![MediaPayload::Bytes {
                bytes: b"ID3-generated-music".to_vec(),
                mime: "audio/mpeg".to_owned(),
            }],
            ..GenOutput::default()
        })));

        let estimate = estimate_series_music(&env.engine, 90.0)
            .await
            .expect("estimate");
        assert!(estimate.micros() > 0);
        assert_eq!(env.eleven.submit_calls(), 0, "estimating is free");
        let refused = estimate_series_music(&env.engine, 0.0).await.unwrap_err();
        assert_violation(&refused, "durationS", "durationS.invalid");

        let generated =
            generate_series_music(&env.engine, series.id, "ukulélé joyeux", 90.0, "Ukulélé")
                .await
                .expect("generated");

        // The wire format the screen reads (`GeneratedMusic` in `bindings.ts`).
        let json = wire(&generated);
        assert_eq!(json["cost"], estimate.micros());
        let track = &json["series"]["backgroundMusic"][0];
        assert_eq!(track["title"], "Ukulélé");
        assert_eq!(track["origin"]["kind"], "Generated");
        assert_eq!(env.eleven.submit_calls(), 1, "paid once");
    }

    #[tokio::test]
    async fn the_length_of_the_chosen_recordings_is_measured_before_anything_is_imported() {
        require_ffmpeg!();
        let env = Env::new().await;
        let recording = make_audio(&env.imports(), "rec", 6.0, AudioFormat::Mp3);
        let silence = env.imports().join("notes.txt");
        std::fs::write(&silence, "not a sound").expect("file");

        let durations = probe_audio_durations(
            &env.engine,
            vec![
                recording.to_string_lossy().into_owned(),
                "/nowhere/rec.mp3".to_owned(),
                silence.to_string_lossy().into_owned(),
            ],
        )
        .await;

        // One answer per file, in order; a file that cannot be read has no length (not an error:
        // the engine refuses it when the voice is cloned).
        assert_eq!(durations.len(), 3);
        let length = durations[0].expect("a length").0;
        assert!((length - 6.0).abs() < 0.3, "{length}");
        assert_eq!(durations[1], None);
        assert_eq!(durations[2], None);
        assert_eq!(wire(&durations[0]), json!(durations[0].expect("length").0));
    }

    // ------------------------------------------------------------------------------ wire

    #[test]
    fn the_consent_is_read_from_the_camel_case_wire() {
        let read: CloneConsentDto =
            serde_json::from_value(json!({ "personName": "Rémy", "confirmed": true }))
                .expect("consent");

        assert_eq!(read, consent("Rémy", true));
    }

    #[test]
    fn the_mirrors_have_the_json_of_the_engine_types() {
        let engine = tc_engine::VoiceDesignPreviews {
            previews: vec![tc_engine::DesignedPreview {
                generated_voice_id: "gen-1".to_owned(),
                audio_path: tc_domain::AssetPath::new("previews/design-gen-1.mp3").expect("path"),
                duration_s: Some(3.5),
            }],
            cost_estimate: tc_domain::UsdMicros::new(42_000),
        };

        let mirrored = VoiceDesignPreviewsDto::from(engine.clone());

        assert_eq!(wire(&mirrored), wire(&engine));
    }

    #[test]
    fn the_new_commands_are_registered_for_the_bindings() {
        let path = tempfile::tempdir()
            .expect("temp dir")
            .keep()
            .join("bindings.ts");
        crate::export_bindings(&crate::specta_builder(), &path.to_string_lossy()).expect("export");

        let bindings = std::fs::read_to_string(&path).expect("bindings");

        for name in [
            "voiceDesignEstimate",
            "voiceDesignPreviews",
            "voiceDesignSave",
            "voiceClone",
            "audioFilesDurations",
            "seriesMusicImport",
            "seriesMusicRemove",
            "seriesMusicEstimate",
            "seriesMusicGenerate",
        ] {
            assert!(bindings.contains(&format!("\t{name}: (")), "{name}");
        }
    }
}
