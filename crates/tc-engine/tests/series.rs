//! T033: the series service (US2): series, characters, sets, branding, voices. Everything runs
//! against a temporary workspace, wiremock servers and an in-memory keychain: nothing is paid
//! (constitution IV). The media are real: the reference images of `assets/characters/*.jpg`
//! and the audio `assets/sounds/generic.mp3` (44.4 s) are copied to a temporary folder first,
//! the way a user imports them. Written before the implementation.
//!
//! Scenarios 1-4 of US2 are named in the tests; scenarios 5-6 (voice design, cloning) belong to
//! T036/T037.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use secrecy::SecretString;
use tc_domain::{
    AssetPath, AudioClip, Capability, Episode, EpisodeStage, Framing, LanguageTag, LogoPosition,
    ProviderId, Script, Series, Shot, UsdMicros, VoiceAssignment, VoiceOrigin, VoiceSettings,
};
use tc_engine::series::{
    BrandingPatch, BrandingSlot, CharacterPatch, EndCardPatch, IntroPatch, LogoPatch, NewSeries,
    SeriesPatch, SetPatch,
};
use tc_engine::{AppError, AppErrorKind, Engine, EngineConfig, RecordingSink};
use tc_providers::ProviderRegistry;
use tc_secrets::{MemoryStore, SecretStore as _};
use tc_store::{EpisodeRepo, SeriesRepo};
use tc_testkit::audit::{secrets_audit, test_keys};
use tc_testkit::media::{AudioFormat, make_audio, make_png};
use tc_testkit::mock::{MockProvider, MockProviders};
use tc_testkit::require_ffmpeg;

// ------------------------------------------------------------------------------------ helpers

fn eleven() -> ProviderId {
    ProviderId::new("elevenlabs").unwrap()
}

/// `assets/` of the repository: the real files of the creator.
fn assets_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets")
}

/// The real character images, copied (with their names) into `dir`, sorted by name.
fn copy_character_images(dir: &Path) -> Vec<PathBuf> {
    let mut sources: Vec<PathBuf> = std::fs::read_dir(assets_dir().join("characters"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "jpg"))
        .collect();
    sources.sort();
    assert!(
        sources.len() >= 9,
        "the repository ships 9 character photos"
    );
    sources
        .into_iter()
        .map(|source| {
            let copy = dir.join(source.file_name().unwrap());
            std::fs::copy(&source, &copy).unwrap();
            copy
        })
        .collect()
}

/// The real audio file (44.4 s), copied into `dir`.
fn copy_generic_mp3(dir: &Path) -> PathBuf {
    let copy = dir.join("generic.mp3");
    std::fs::copy(assets_dir().join("sounds/generic.mp3"), &copy).unwrap();
    copy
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

fn new_series(name: &str) -> NewSeries {
    NewSeries {
        name: name.to_owned(),
        language: LanguageTag::default(),
        style_prompt: None,
        bible: None,
    }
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

fn series_json(env: &Env, series: &Series) -> Vec<u8> {
    let handle = SeriesRepo::new(env.engine.workspace())
        .find(series.id)
        .unwrap();
    std::fs::read(handle.document_path()).unwrap()
}

fn series_dir(env: &Env, series: &Series) -> PathBuf {
    SeriesRepo::new(env.engine.workspace())
        .find(series.id)
        .unwrap()
        .dir
}

/// An engine over a temporary workspace, the mock providers and an in-memory keychain, and a
/// folder with the files the user imports.
struct Env {
    engine: Arc<Engine>,
    mocks: MockProviders,
    secrets: Arc<MemoryStore>,
    tmp: tempfile::TempDir,
    /// The real photos, copied.
    photos: Vec<PathBuf>,
    /// The real audio file, copied.
    jingle: PathBuf,
}

async fn open_engine(
    workspace: PathBuf,
    secrets: &Arc<MemoryStore>,
    registry: ProviderRegistry,
) -> Arc<Engine> {
    Engine::open(EngineConfig {
        workspace_dir: workspace,
        secret_store: secrets.clone(),
        registry,
        event_sink: Arc::new(RecordingSink::new()),
        catalog_override: None,
    })
    .await
    .unwrap()
}

impl Env {
    async fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let mocks = MockProviders::start().await;
        let secrets = Arc::new(MemoryStore::new());
        let engine = open_engine(tmp.path().join("workspace"), &secrets, mocks.registry()).await;
        let imports = tmp.path().join("imports");
        std::fs::create_dir_all(&imports).unwrap();
        let photos = copy_character_images(&imports);
        let jingle = copy_generic_mp3(&imports);
        Self {
            engine,
            mocks,
            secrets,
            tmp,
            photos,
            jingle,
        }
    }

    fn imports(&self) -> PathBuf {
        self.tmp.path().join("imports")
    }

    fn workspace(&self) -> PathBuf {
        self.tmp.path().join("workspace")
    }

    /// "Restarts the application": closes the engine and opens a new one on the same workspace.
    async fn restart(mut self) -> Self {
        let workspace = self.workspace();
        drop(self.engine);
        self.engine = open_engine(workspace, &self.secrets, self.mocks.registry()).await;
        self
    }

    async fn connect_elevenlabs(&self) {
        self.secrets
            .set(
                "elevenlabs",
                SecretString::from(test_keys().elevenlabs.to_owned()),
            )
            .await
            .unwrap();
    }

    /// « Mr Lonely Comedy » with its bible.
    async fn mr_lonely(&self) -> Series {
        self.engine
            .series_create(NewSeries {
                name: "Mr Lonely Comedy".into(),
                language: LanguageTag::default(),
                style_prompt: Some("Dessin animé 2D, gros contours noirs, aplats vifs.".into()),
                bible: Some(
                    "Mr Lonely est blasé et vit seul au milieu d'un salon années 70.".into(),
                ),
            })
            .await
            .unwrap()
    }

    /// The series with characters « Mr Lonely » (photos 0 and 1) and « Bleu » (photos 2 and 3),
    /// each with two real images.
    async fn cast(&self) -> Series {
        let id = self.mr_lonely().await.id;
        self.engine
            .character_create(id, "Mr Lonely", "Quinquagénaire blasé en peignoir bleu.")
            .await
            .unwrap();
        let series = self
            .engine
            .character_create(id, "Bleu", "Perruche sarcastique.")
            .await
            .unwrap();
        let (hero, bird) = (series.characters[0].id, series.characters[1].id);
        for (character, photos) in [(hero, &self.photos[0..2]), (bird, &self.photos[2..4])] {
            for photo in photos {
                self.engine
                    .character_import_image(id, character, photo)
                    .await
                    .unwrap();
            }
        }
        self.engine.series_get(id).await.unwrap()
    }

    /// Creates an episode of `series` with `cast` (and no script yet).
    fn episode(&self, series: &Series, cast: Vec<tc_domain::CharacterId>) -> Episode {
        let repo = SeriesRepo::new(self.engine.workspace());
        let handle = repo.find(series.id).unwrap();
        let episode = Episode::new(
            series.id,
            "Le téléphone rose",
            "Mr Lonely découvre que son téléphone rose attire les regards.",
            cast,
            UsdMicros::from_dollars(25),
        );
        EpisodeRepo::new(self.engine.workspace())
            .create(&handle, &episode)
            .unwrap();
        episode
    }
}

fn character_names(series: &Series) -> Vec<String> {
    series.characters.iter().map(|c| c.name.clone()).collect()
}

// ------------------------------------------------------------------- series (FR-006, FR-008a)

#[tokio::test]
async fn a_series_is_created_with_its_bible_listed_read_and_updated() {
    let env = Env::new().await;
    assert!(env.engine.series_list().await.unwrap().is_empty());

    let created = env.mr_lonely().await;

    assert_eq!(created.name, "Mr Lonely Comedy");
    assert_eq!(created.language.as_str(), "fr-FR");
    assert_eq!(
        created.bible,
        "Mr Lonely est blasé et vit seul au milieu d'un salon années 70."
    );
    assert_eq!(
        created.style.prompt,
        "Dessin animé 2D, gros contours noirs, aplats vifs."
    );
    assert!(created.characters.is_empty() && created.sets.is_empty());

    let listed = env.engine.series_list().await.unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(
        (listed[0].id, listed[0].name.as_str()),
        (created.id, "Mr Lonely Comedy")
    );
    assert_eq!(listed[0].episode_count, 0);
    assert_eq!(env.engine.series_get(created.id).await.unwrap(), created);

    let updated = env
        .engine
        .series_update(
            created.id,
            SeriesPatch {
                name: Some("Mr Lonely Show".into()),
                language: Some(LanguageTag::new("en-US").unwrap()),
                style_prompt: Some("Flat 2D.".into()),
                bible: Some("New bible.".into()),
                default_budget_cap: Some(Some(UsdMicros::from_dollars(10))),
            },
        )
        .await
        .unwrap();
    assert_eq!(updated.name, "Mr Lonely Show");
    assert_eq!(updated.language.as_str(), "en-US");
    assert_eq!(updated.style.prompt, "Flat 2D.");
    assert_eq!(updated.bible, "New bible.");
    assert_eq!(
        updated.default_budget_cap,
        Some(UsdMicros::from_dollars(10))
    );
    assert_eq!(updated.id, created.id);
    assert!(updated.updated_at >= created.updated_at);

    // A patch only changes what it carries; the cap can be cleared.
    let again = env
        .engine
        .series_update(
            created.id,
            SeriesPatch {
                default_budget_cap: Some(None),
                ..SeriesPatch::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(again.name, "Mr Lonely Show");
    assert_eq!(again.default_budget_cap, None);
}

#[tokio::test]
async fn an_invalid_series_is_refused_with_every_violation_and_nothing_is_written() {
    let env = Env::new().await;

    let error = env
        .engine
        .series_create(new_series("  "))
        .await
        .unwrap_err();
    assert_violation(&error, "name", "name.empty");
    assert!(env.engine.series_list().await.unwrap().is_empty());
    assert!(
        tree(&env.workspace().join("series")).is_empty(),
        "no folder was created"
    );

    let series = env.mr_lonely().await;
    let before = series_json(&env, &series);
    let error = env
        .engine
        .series_update(
            series.id,
            SeriesPatch {
                name: Some("x".repeat(81)),
                bible: Some("b".repeat(6001)),
                style_prompt: Some("s".repeat(2001)),
                default_budget_cap: Some(Some(UsdMicros::new(-1))),
                ..SeriesPatch::default()
            },
        )
        .await
        .unwrap_err();
    let found = violations(&error);
    for expected in [
        ("name", "name.tooLong"),
        ("bible", "bible.tooLong"),
        ("style.prompt", "prompt.tooLong"),
        ("defaultBudgetCap", "defaultBudgetCap.negative"),
    ] {
        assert!(
            found.contains(&(expected.0.to_owned(), expected.1.to_owned())),
            "{expected:?} missing from {found:?}"
        );
    }
    assert_eq!(series_json(&env, &series), before, "series.json untouched");
}

#[tokio::test]
async fn an_unknown_series_is_not_found() {
    let env = Env::new().await;
    let error = env
        .engine
        .series_get(tc_domain::SeriesId::new())
        .await
        .unwrap_err();
    assert_eq!(error.kind, AppErrorKind::NotFound);
}

#[tokio::test]
async fn style_images_are_copied_and_limited_to_six() {
    let env = Env::new().await;
    let series = env.mr_lonely().await;

    let mut current = series.clone();
    for photo in &env.photos[0..6] {
        current = env
            .engine
            .series_import_style_image(series.id, photo)
            .await
            .unwrap();
    }
    let images: Vec<&str> = current.style.images.iter().map(AssetPath::as_str).collect();
    assert_eq!(
        images,
        [
            "style/style-01.jpg",
            "style/style-02.jpg",
            "style/style-03.jpg",
            "style/style-04.jpg",
            "style/style-05.jpg",
            "style/style-06.jpg"
        ]
    );
    let dir = series_dir(&env, &series);
    assert_eq!(
        std::fs::read(dir.join("style/style-03.jpg")).unwrap(),
        std::fs::read(&env.photos[2]).unwrap()
    );

    let error = env
        .engine
        .series_import_style_image(series.id, &env.photos[6])
        .await
        .unwrap_err();
    assert_violation(&error, "style.images", "images.tooMany");
    assert_eq!(tree(&dir.join("style")).len(), 6, "no seventh file");
}

// ----------------------------------------------------------- characters (FR-007, US2 scenarios 1, 3)

#[tokio::test]
async fn two_characters_with_two_real_images_each_are_imported_and_survive_a_restart() {
    let env = Env::new().await;

    let series = env.cast().await;

    assert_eq!(character_names(&series), ["Mr Lonely", "Bleu"]);
    let dir = series_dir(&env, &series);
    for (character, photos) in [
        (&series.characters[0], &env.photos[0..2]),
        (&series.characters[1], &env.photos[2..4]),
    ] {
        let expected: Vec<String> = (1..=2)
            .map(|n| format!("characters/{}/ref-0{n}.jpg", character.id))
            .collect();
        let stored: Vec<&str> = character
            .reference_images
            .iter()
            .map(AssetPath::as_str)
            .collect();
        assert_eq!(stored, expected);
        for (path, photo) in character.reference_images.iter().zip(photos) {
            assert_eq!(
                std::fs::read(dir.join(path.as_str())).unwrap(),
                std::fs::read(photo).unwrap(),
                "{path} is a copy of the imported photo"
            );
        }
    }
    // The imported series is a valid one.
    assert_eq!(series.validate(), Ok(()));

    // Close and reopen: everything is there (US2 independent test).
    let id = series.id;
    let env = env.restart().await;
    let reloaded = env.engine.series_get(id).await.unwrap();
    assert_eq!(reloaded, series);
    assert_eq!(env.engine.series_list().await.unwrap().len(), 1);
}

#[tokio::test]
async fn a_file_that_is_not_an_image_is_refused_and_nothing_is_written() {
    let env = Env::new().await;
    let series = env.cast().await;
    let hero = series.characters[0].id;
    let dir = series_dir(&env, &series);
    let before_files = tree(&dir);
    let before_json = series_json(&env, &series);

    // A text file wearing a .png name (US2 scenario 3).
    let fake = env.imports().join("not-an-image.png");
    std::fs::write(&fake, "this is just text, not a PNG").unwrap();
    let error = env
        .engine
        .character_import_image(series.id, hero, &fake)
        .await
        .unwrap_err();

    assert_eq!(error.kind, AppErrorKind::Validation);
    assert_eq!(error.i18n_key, "errors.unsupportedMedia");
    assert_eq!(tree(&dir), before_files, "no file was written");
    assert_eq!(series_json(&env, &series), before_json);

    // Audio given as an image is refused as well.
    let error = env
        .engine
        .character_import_image(series.id, hero, &env.jingle)
        .await
        .unwrap_err();
    assert_eq!(error.i18n_key, "errors.unsupportedMedia");
    // And a file that does not exist is not found.
    let error = env
        .engine
        .character_import_image(series.id, hero, &env.imports().join("missing.jpg"))
        .await
        .unwrap_err();
    assert_eq!(error.kind, AppErrorKind::NotFound);
    assert_eq!(tree(&dir), before_files);
}

#[tokio::test]
async fn an_image_over_20_mib_is_refused_and_nothing_is_written() {
    let env = Env::new().await;
    let series = env.cast().await;
    let hero = series.characters[0].id;
    let dir = series_dir(&env, &series);
    let before_files = tree(&dir);

    let big = env.imports().join("huge.png");
    let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
    bytes.resize(20 * 1024 * 1024 + 1, 0);
    std::fs::write(&big, bytes).unwrap();
    let error = env
        .engine
        .character_import_image(series.id, hero, &big)
        .await
        .unwrap_err();

    assert_eq!(error.kind, AppErrorKind::Validation);
    assert_eq!(error.i18n_key, "errors.fileTooLarge");
    assert_eq!(tree(&dir), before_files);
}

#[tokio::test]
async fn an_image_smaller_than_256_pixels_is_refused_and_removed() {
    require_ffmpeg!();
    let env = Env::new().await;
    let series = env.cast().await;
    let hero = series.characters[0].id;
    let dir = series_dir(&env, &series);
    let before_files = tree(&dir);
    let before_json = series_json(&env, &series);

    let tiny = make_png(&env.imports(), "tiny", 200, 300, [200, 30, 30]);
    let error = env
        .engine
        .character_import_image(series.id, hero, &tiny)
        .await
        .unwrap_err();

    assert_violation(
        &error,
        "characters[0].referenceImages",
        "referenceImages.tooSmall",
    );
    assert_eq!(tree(&dir), before_files, "the copy was removed");
    assert_eq!(series_json(&env, &series), before_json);

    // 256 px on the short side is enough.
    let enough = make_png(&env.imports(), "enough", 256, 400, [30, 30, 200]);
    let updated = env
        .engine
        .character_import_image(series.id, hero, &enough)
        .await
        .unwrap();
    assert_eq!(updated.characters[0].reference_images.len(), 3);
    assert!(
        updated.characters[0]
            .reference_images
            .last()
            .unwrap()
            .as_str()
            .ends_with("ref-03.png")
    );
}

#[tokio::test]
async fn a_character_holds_at_most_eight_images() {
    let env = Env::new().await;
    let series = env.mr_lonely().await;
    let series = env
        .engine
        .character_create(series.id, "Mr Lonely", "")
        .await
        .unwrap();
    let hero = series.characters[0].id;
    for photo in &env.photos[0..8] {
        env.engine
            .character_import_image(series.id, hero, photo)
            .await
            .unwrap();
    }
    let dir = series_dir(&env, &series);
    let before = tree(&dir);

    let error = env
        .engine
        .character_import_image(series.id, hero, &env.photos[8])
        .await
        .unwrap_err();

    assert_violation(
        &error,
        "characters[0].referenceImages",
        "referenceImages.tooMany",
    );
    assert_eq!(tree(&dir), before, "no ninth file");
}

#[tokio::test]
async fn removing_an_image_deletes_its_file_and_a_foreign_path_is_refused() {
    let env = Env::new().await;
    let series = env.cast().await;
    let (hero, bird) = (series.characters[0].clone(), series.characters[1].clone());
    let dir = series_dir(&env, &series);
    let first = hero.reference_images[0].clone();
    assert!(dir.join(first.as_str()).is_file());

    let updated = env
        .engine
        .character_remove_image(series.id, hero.id, &first)
        .await
        .unwrap();

    assert_eq!(
        updated.characters[0].reference_images,
        [hero.reference_images[1].clone()]
    );
    assert!(!dir.join(first.as_str()).exists(), "the file is deleted");
    assert!(dir.join(hero.reference_images[1].as_str()).is_file());

    // The image of another character cannot be removed through this one.
    let error = env
        .engine
        .character_remove_image(series.id, hero.id, &bird.reference_images[0])
        .await
        .unwrap_err();
    assert_eq!(error.kind, AppErrorKind::NotFound);
    assert!(dir.join(bird.reference_images[0].as_str()).is_file());
}

#[tokio::test]
async fn a_character_is_edited_and_names_stay_unique_whatever_their_case() {
    let env = Env::new().await;
    let series = env.cast().await;
    let (hero, bird) = (series.characters[0].id, series.characters[1].id);

    let updated = env
        .engine
        .character_update(
            series.id,
            hero,
            CharacterPatch {
                name: Some("Monsieur Lonely".into()),
                description: Some("Nouvelle description.".into()),
                ..CharacterPatch::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(updated.characters[0].name, "Monsieur Lonely");
    assert_eq!(updated.characters[0].description, "Nouvelle description.");

    let before = series_json(&env, &series);
    let error = env
        .engine
        .character_update(
            series.id,
            bird,
            CharacterPatch {
                name: Some("MONSIEUR lonely".into()),
                ..CharacterPatch::default()
            },
        )
        .await
        .unwrap_err();
    assert_violation(&error, "characters[1].name", "name.duplicate");
    let error = env
        .engine
        .character_create(series.id, "monsieur LONELY", "")
        .await
        .unwrap_err();
    assert_violation(&error, "characters[2].name", "name.duplicate");
    let error = env
        .engine
        .character_create(series.id, "x".repeat(41), "")
        .await
        .unwrap_err();
    assert_violation(&error, "characters[2].name", "name.tooLong");
    assert_eq!(
        series_json(&env, &series),
        before,
        "the refused changes left series.json as the first update wrote it"
    );

    let error = env
        .engine
        .character_update(
            series.id,
            tc_domain::CharacterId::new(),
            CharacterPatch::default(),
        )
        .await
        .unwrap_err();
    assert_eq!(error.kind, AppErrorKind::NotFound);
}

#[tokio::test]
async fn a_voice_is_assigned_changed_and_removed_but_never_a_cloned_one_without_consent() {
    let env = Env::new().await;
    let series = env.cast().await;
    let hero = series.characters[0].id;
    let voice = VoiceAssignment::library(eleven(), "21m00Tcm4TlvDq8ikWAM", "Rachel");

    let updated = env
        .engine
        .character_update(
            series.id,
            hero,
            CharacterPatch {
                voice: Some(Some(voice.clone())),
                ..CharacterPatch::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(updated.characters[0].voice, Some(voice.clone()));

    // Settings are validated (speed 0.7..1.2).
    let mut wrong = voice.clone();
    wrong.settings = VoiceSettings {
        speed: 3.0,
        ..VoiceSettings::default()
    };
    let error = env
        .engine
        .character_update(
            series.id,
            hero,
            CharacterPatch {
                voice: Some(Some(wrong)),
                ..CharacterPatch::default()
            },
        )
        .await
        .unwrap_err();
    assert_violation(
        &error,
        "characters[0].voice.settings.speed",
        "speed.outOfRange",
    );

    // A voice that claims to be cloned cannot be attached here: cloning has its own flow, which
    // collects the consent of the person (FR-008d).
    let mut cloned = voice.clone();
    cloned.origin = VoiceOrigin::Cloned {
        consent: tc_domain::CloneConsent {
            person_name: "Someone".into(),
            confirmed_at: tc_domain::now(),
            sample_files: vec![AssetPath::new("characters/x/voice-samples/a.mp3").unwrap()],
        },
    };
    let error = env
        .engine
        .character_update(
            series.id,
            hero,
            CharacterPatch {
                voice: Some(Some(cloned)),
                ..CharacterPatch::default()
            },
        )
        .await
        .unwrap_err();
    assert_violation(&error, "characters[0].voice.origin", "origin.notAllowed");

    // `null` removes the voice; an absent field leaves it alone.
    let untouched = env
        .engine
        .character_update(series.id, hero, CharacterPatch::default())
        .await
        .unwrap();
    assert_eq!(untouched.characters[0].voice, Some(voice));
    let removed = env
        .engine
        .character_update(
            series.id,
            hero,
            CharacterPatch {
                voice: Some(None),
                ..CharacterPatch::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(removed.characters[0].voice, None);
}

#[test]
fn a_patch_distinguishes_a_null_voice_from_an_absent_one() {
    let absent: CharacterPatch = serde_json::from_str(r#"{"name":"A"}"#).unwrap();
    assert_eq!(absent.voice, None);
    let null: CharacterPatch = serde_json::from_str(r#"{"voice":null}"#).unwrap();
    assert_eq!(null.voice, Some(None));
    let cap: SeriesPatch = serde_json::from_str(r#"{"defaultBudgetCap":null}"#).unwrap();
    assert_eq!(cap.default_budget_cap, Some(None));
    let cap: SeriesPatch = serde_json::from_str(r#"{"defaultBudgetCap":5000000}"#).unwrap();
    assert_eq!(
        cap.default_budget_cap,
        Some(Some(UsdMicros::from_dollars(5)))
    );
    let none: SeriesPatch = serde_json::from_str("{}").unwrap();
    assert_eq!(none, SeriesPatch::default());
}

// --------------------------------------------------------------------- sets (FR-008b, scenario 4)

#[tokio::test]
async fn a_set_is_created_with_its_images_edited_and_deleted() {
    let env = Env::new().await;
    let series = env.mr_lonely().await;

    let series = env
        .engine
        .set_create(
            series.id,
            "Salon au rideau jaune",
            "Salon années 70, rideau jaune moutarde.",
        )
        .await
        .unwrap();
    assert_eq!(series.sets.len(), 1);
    let salon = series.sets[0].id;
    let series = env
        .engine
        .set_import_image(series.id, salon, &env.photos[4])
        .await
        .unwrap();
    let series = env
        .engine
        .set_import_image(series.id, salon, &env.photos[5])
        .await
        .unwrap();

    let stored: Vec<&str> = series.sets[0]
        .reference_images
        .iter()
        .map(AssetPath::as_str)
        .collect();
    assert_eq!(
        stored,
        [
            format!("sets/{salon}/ref-01.jpg"),
            format!("sets/{salon}/ref-02.jpg")
        ]
    );
    let dir = series_dir(&env, &series);
    assert_eq!(
        std::fs::read(dir.join(stored[1])).unwrap(),
        std::fs::read(&env.photos[5]).unwrap()
    );
    assert_eq!(series.validate(), Ok(()));

    let renamed = env
        .engine
        .set_update(
            series.id,
            salon,
            SetPatch {
                name: Some("Salon".into()),
                description: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(renamed.sets[0].name, "Salon");
    assert_eq!(
        renamed.sets[0].description,
        "Salon années 70, rideau jaune moutarde."
    );

    // Names are unique; a set holds at most 6 images.
    let error = env
        .engine
        .set_create(series.id, "SALON", "")
        .await
        .unwrap_err();
    assert_violation(&error, "sets[1].name", "name.duplicate");
    for photo in &env.photos[0..4] {
        env.engine
            .set_import_image(series.id, salon, photo)
            .await
            .unwrap();
    }
    let error = env
        .engine
        .set_import_image(series.id, salon, &env.photos[6])
        .await
        .unwrap_err();
    assert_violation(&error, "sets[0].referenceImages", "referenceImages.tooMany");

    let first = env.engine.series_get(series.id).await.unwrap().sets[0].reference_images[0].clone();
    let removed = env
        .engine
        .set_remove_image(series.id, salon, &first)
        .await
        .unwrap();
    assert_eq!(removed.sets[0].reference_images.len(), 5);
    assert!(!dir.join(first.as_str()).exists());

    let deleted = env.engine.set_delete(series.id, salon).await.unwrap();
    assert!(deleted.sets.is_empty());
    assert!(
        !dir.join("sets").join(salon.to_string()).exists(),
        "folder removed"
    );
}

// ----------------------------------------------------------------------- deletion is guarded

#[tokio::test]
async fn a_character_used_by_an_unexported_episode_cannot_be_deleted() {
    let env = Env::new().await;
    let series = env.cast().await;
    let (hero, bird) = (series.characters[0].id, series.characters[1].id);
    let episode = env.episode(&series, vec![hero]);
    let dir = series_dir(&env, &series);
    let before = series_json(&env, &series);

    let error = env
        .engine
        .character_delete(series.id, hero)
        .await
        .unwrap_err();

    assert_eq!(error.kind, AppErrorKind::Conflict);
    assert_eq!(error.i18n_key, "errors.characterInUse");
    assert!(
        error.params["episodes"]
            .to_string()
            .contains("Le téléphone rose")
    );
    assert_eq!(series_json(&env, &series), before);
    assert!(dir.join("characters").join(hero.to_string()).is_dir());

    // Whatever the stage short of "exported".
    for stage in [EpisodeStage::ScriptDraft, EpisodeStage::Assembly] {
        env.engine
            .with_episode(series.id, episode.id, move |_, e| {
                e.stage = stage;
                Ok(())
            })
            .await
            .unwrap();
        let error = env
            .engine
            .character_delete(series.id, hero)
            .await
            .unwrap_err();
        assert_eq!(error.kind, AppErrorKind::Conflict, "{stage:?}");
    }

    // An unused character goes: its entry and its folder.
    let updated = env.engine.character_delete(series.id, bird).await.unwrap();
    assert_eq!(character_names(&updated), ["Mr Lonely"]);
    assert!(!dir.join("characters").join(bird.to_string()).exists());

    // Once the episode is exported, nothing holds the character back.
    env.engine
        .with_episode(series.id, episode.id, |_, e| {
            e.stage = EpisodeStage::Exported;
            Ok(())
        })
        .await
        .unwrap();
    let updated = env.engine.character_delete(series.id, hero).await.unwrap();
    assert!(updated.characters.is_empty());
    assert!(!dir.join("characters").join(hero.to_string()).exists());
    assert_eq!(
        env.engine
            .character_delete(series.id, hero)
            .await
            .unwrap_err()
            .kind,
        AppErrorKind::NotFound
    );
}

#[tokio::test]
async fn a_set_used_by_a_shot_of_an_unexported_episode_cannot_be_deleted() {
    let env = Env::new().await;
    let series = env.cast().await;
    let series = env
        .engine
        .set_create(series.id, "Salon au rideau jaune", "")
        .await
        .unwrap();
    let salon = series.sets[0].id;
    let series = env
        .engine
        .set_import_image(series.id, salon, &env.photos[4])
        .await
        .unwrap();
    let episode = env.episode(&series, vec![series.characters[0].id]);
    env.engine
        .with_episode(series.id, episode.id, move |_, e| {
            let mut shot = Shot::new("Mr Lonely devant le rideau.", Framing::Medium);
            shot.set_id = Some(salon);
            e.script = Some(Script { shots: vec![shot] });
            Ok(())
        })
        .await
        .unwrap();

    let error = env.engine.set_delete(series.id, salon).await.unwrap_err();
    assert_eq!(error.kind, AppErrorKind::Conflict);
    assert_eq!(error.i18n_key, "errors.setInUse");
    assert_eq!(
        env.engine.series_get(series.id).await.unwrap().sets.len(),
        1
    );

    env.engine
        .with_episode(series.id, episode.id, |_, e| {
            e.stage = EpisodeStage::Exported;
            Ok(())
        })
        .await
        .unwrap();
    assert!(
        env.engine
            .set_delete(series.id, salon)
            .await
            .unwrap()
            .sets
            .is_empty()
    );
}

// ------------------------------------------------------------------------ branding (FR-008c)

#[tokio::test]
async fn the_logo_intro_and_end_card_images_go_to_fixed_names_and_replace_the_previous_ones() {
    require_ffmpeg!();
    let env = Env::new().await;
    let series = env.mr_lonely().await;
    let dir = series_dir(&env, &series);
    let logo = make_png(&env.imports(), "logo-a", 300, 300, [250, 250, 250]);
    let logo_b = make_png(&env.imports(), "logo-b", 300, 300, [10, 10, 10]);

    let updated = env
        .engine
        .branding_import(series.id, BrandingSlot::Logo, &logo)
        .await
        .unwrap();
    let branding = updated.branding.clone().unwrap();
    let stored = branding.logo.clone().unwrap();
    assert_eq!(stored.image.as_str(), "branding/logo.png");
    assert_eq!(stored.position, LogoPosition::TopLeft);
    assert!((stored.opacity - 0.85).abs() < 1e-6 && (stored.width_pct - 18.0).abs() < 1e-6);
    assert_eq!(
        std::fs::read(dir.join("branding/logo.png")).unwrap(),
        std::fs::read(&logo).unwrap()
    );

    // Settings survive the replacement of the image, which is overwritten, not duplicated.
    env.engine
        .branding_update(
            series.id,
            BrandingPatch {
                logo: Some(LogoPatch {
                    position: Some(LogoPosition::BottomRight),
                    opacity: Some(0.5),
                    width_pct: Some(25.0),
                }),
                ..BrandingPatch::default()
            },
        )
        .await
        .unwrap();
    let updated = env
        .engine
        .branding_import(series.id, BrandingSlot::Logo, &logo_b)
        .await
        .unwrap();
    let stored = updated.branding.clone().unwrap().logo.unwrap();
    assert_eq!(stored.image.as_str(), "branding/logo.png");
    assert_eq!(stored.position, LogoPosition::BottomRight);
    assert!((stored.opacity - 0.5).abs() < 1e-6 && (stored.width_pct - 25.0).abs() < 1e-6);
    assert_eq!(
        std::fs::read(dir.join("branding/logo.png")).unwrap(),
        std::fs::read(&logo_b).unwrap()
    );
    assert_eq!(tree(&dir.join("branding")), ["logo.png"], "one logo file");

    // A JPEG after a PNG: the new extension is used and the old file is gone.
    let updated = env
        .engine
        .branding_import(series.id, BrandingSlot::Logo, &env.photos[0])
        .await
        .unwrap();
    assert_eq!(
        updated.branding.unwrap().logo.unwrap().image.as_str(),
        "branding/logo.jpg"
    );
    assert_eq!(tree(&dir.join("branding")), ["logo.jpg"]);

    // Intro and end card.
    let updated = env
        .engine
        .branding_import(series.id, BrandingSlot::Intro, &env.photos[1])
        .await
        .unwrap();
    let updated = env
        .engine
        .branding_import(updated.id, BrandingSlot::EndCard, &env.photos[2])
        .await
        .unwrap();
    let branding = updated.branding.unwrap();
    assert_eq!(branding.intro.unwrap().image.as_str(), "branding/intro.jpg");
    let end_card = branding.end_card.unwrap();
    assert_eq!(end_card.image.as_str(), "branding/endcard.jpg");
    assert!(
        (end_card.duration_s - 2.0).abs() < 1e-6,
        "2 s without audio"
    );
    assert_eq!(
        tree(&dir.join("branding")),
        ["endcard.jpg", "intro.jpg", "logo.jpg"]
    );
}

#[tokio::test]
async fn an_audio_file_is_imported_and_a_clip_is_checked_against_its_real_duration() {
    require_ffmpeg!();
    let env = Env::new().await;
    let series = env.mr_lonely().await;
    let dir = series_dir(&env, &series);
    let series = env
        .engine
        .branding_import(series.id, BrandingSlot::Intro, &env.photos[0])
        .await
        .unwrap();
    let series = env
        .engine
        .branding_import(series.id, BrandingSlot::EndCard, &env.photos[1])
        .await
        .unwrap();

    // The chain's jingle: copied as audio-01.mp3.
    let series = env
        .engine
        .branding_import(series.id, BrandingSlot::Audio, &env.jingle)
        .await
        .unwrap();
    let audio = series.branding.clone().unwrap().audio_files;
    assert_eq!(
        audio.iter().map(AssetPath::as_str).collect::<Vec<_>>(),
        ["branding/audio-01.mp3"]
    );
    assert_eq!(
        std::fs::read(dir.join("branding/audio-01.mp3")).unwrap(),
        std::fs::read(&env.jingle).unwrap()
    );
    let duration = env
        .engine
        .branding_audio_duration_s(series.id, &audio[0])
        .await
        .unwrap();
    assert!(
        (duration - 44.4).abs() < 0.2,
        "generic.mp3 lasts 44.4 s, got {duration}"
    );

    // 2.0 s -> 5.5 s of a 44.4 s file is fine; the intro lasts as long as the excerpt.
    let jingle = audio[0].clone();
    let updated = env
        .engine
        .branding_update(
            series.id,
            BrandingPatch {
                intro: Some(IntroPatch {
                    audio: Some(Some(AudioClip::new(jingle.clone(), 2.0, 5.5))),
                    ..IntroPatch::default()
                }),
                ..BrandingPatch::default()
            },
        )
        .await
        .unwrap();
    let intro = updated.branding.clone().unwrap().intro.unwrap();
    assert_eq!(intro.audio.as_ref().unwrap().in_s, 2.0);
    assert_eq!(intro.audio.as_ref().unwrap().out_s, 5.5);
    assert!(
        (intro.duration_s - 3.5).abs() < 1e-6,
        "duration = the excerpt"
    );

    // An out point past the end of the file is refused: nothing changes.
    let before = series_json(&env, &updated);
    let error = env
        .engine
        .branding_update(
            series.id,
            BrandingPatch {
                intro: Some(IntroPatch {
                    audio: Some(Some(AudioClip::new(jingle.clone(), 2.0, 50.0))),
                    ..IntroPatch::default()
                }),
                ..BrandingPatch::default()
            },
        )
        .await
        .unwrap_err();
    assert_violation(&error, "branding.intro.audio.outS", "outS.exceedsFile");
    assert_eq!(series_json(&env, &updated), before);
    // The end card is checked too, and the report lists every fault at once.
    let error = env
        .engine
        .branding_update(
            series.id,
            BrandingPatch {
                intro: Some(IntroPatch {
                    audio: Some(Some(AudioClip::new(jingle.clone(), 6.0, 5.0))),
                    ..IntroPatch::default()
                }),
                end_card: Some(EndCardPatch {
                    audio: Some(Some(AudioClip::new(jingle.clone(), 40.0, 45.0))),
                    ..EndCardPatch::default()
                }),
                ..BrandingPatch::default()
            },
        )
        .await
        .unwrap_err();
    assert_violation(&error, "branding.intro.audio.outS", "outS.outOfRange");
    assert_violation(&error, "branding.endCard.audio.outS", "outS.exceedsFile");
    assert_eq!(series_json(&env, &updated), before);

    // A clip must point at an imported branding audio file.
    let error = env
        .engine
        .branding_update(
            series.id,
            BrandingPatch {
                end_card: Some(EndCardPatch {
                    audio: Some(Some(AudioClip::new(
                        AssetPath::new("branding/audio-09.mp3").unwrap(),
                        0.0,
                        1.0,
                    ))),
                    ..EndCardPatch::default()
                }),
                ..BrandingPatch::default()
            },
        )
        .await
        .unwrap_err();
    assert_violation(&error, "branding.endCard.audio.file", "file.unknown");

    // An end card clip and an explicit duration.
    let updated = env
        .engine
        .branding_update(
            series.id,
            BrandingPatch {
                end_card: Some(EndCardPatch {
                    audio: Some(Some(AudioClip::new(jingle.clone(), 40.0, 44.0))),
                    duration_s: Some(5.0),
                }),
                ..BrandingPatch::default()
            },
        )
        .await
        .unwrap();
    let end_card = updated.branding.unwrap().end_card.unwrap();
    assert!((end_card.duration_s - 5.0).abs() < 1e-6);
    assert_eq!(end_card.audio.unwrap().out_s, 44.0);
}

#[tokio::test]
async fn branding_settings_need_their_image_and_a_text_file_is_not_audio() {
    require_ffmpeg!();
    let env = Env::new().await;
    let series = env.mr_lonely().await;
    let dir = series_dir(&env, &series);

    // No logo imported yet: its settings have nothing to apply to.
    let error = env
        .engine
        .branding_update(
            series.id,
            BrandingPatch {
                logo: Some(LogoPatch {
                    opacity: Some(0.5),
                    ..LogoPatch::default()
                }),
                ..BrandingPatch::default()
            },
        )
        .await
        .unwrap_err();
    assert_violation(&error, "branding.logo", "logo.imageMissing");

    let before = tree(&dir);
    let fake = env.imports().join("jingle.mp3");
    std::fs::write(&fake, "text, not audio").unwrap();
    let error = env
        .engine
        .branding_import(series.id, BrandingSlot::Audio, &fake)
        .await
        .unwrap_err();
    assert_eq!(error.i18n_key, "errors.unsupportedMedia");
    // An image is no audio either, and audio is no logo.
    let error = env
        .engine
        .branding_import(series.id, BrandingSlot::Audio, &env.photos[0])
        .await
        .unwrap_err();
    assert_eq!(error.i18n_key, "errors.unsupportedMedia");
    let error = env
        .engine
        .branding_import(series.id, BrandingSlot::Logo, &env.jingle)
        .await
        .unwrap_err();
    assert_eq!(error.i18n_key, "errors.unsupportedMedia");
    assert_eq!(tree(&dir), before, "nothing was written");

    // Opacity out of range is reported with its path.
    let series = env
        .engine
        .branding_import(series.id, BrandingSlot::Logo, &env.photos[0])
        .await
        .unwrap();
    let error = env
        .engine
        .branding_update(
            series.id,
            BrandingPatch {
                logo: Some(LogoPatch {
                    opacity: Some(1.5),
                    ..LogoPatch::default()
                }),
                ..BrandingPatch::default()
            },
        )
        .await
        .unwrap_err();
    assert_violation(&error, "branding.logo.opacity", "opacity.outOfRange");
}

#[tokio::test]
async fn branding_slots_are_cleared_and_audio_in_use_is_kept() {
    require_ffmpeg!();
    let env = Env::new().await;
    let series = env.mr_lonely().await;
    let dir = series_dir(&env, &series);
    let series = env
        .engine
        .branding_import(series.id, BrandingSlot::Logo, &env.photos[0])
        .await
        .unwrap();
    let series = env
        .engine
        .branding_import(series.id, BrandingSlot::Intro, &env.photos[1])
        .await
        .unwrap();
    let series = env
        .engine
        .branding_import(series.id, BrandingSlot::Audio, &env.jingle)
        .await
        .unwrap();
    let jingle = series.branding.clone().unwrap().audio_files[0].clone();
    env.engine
        .branding_update(
            series.id,
            BrandingPatch {
                intro: Some(IntroPatch {
                    audio: Some(Some(AudioClip::new(jingle.clone(), 0.0, 3.0))),
                    ..IntroPatch::default()
                }),
                ..BrandingPatch::default()
            },
        )
        .await
        .unwrap();

    // The intro uses the jingle: it cannot be removed.
    let error = env
        .engine
        .branding_update(
            series.id,
            BrandingPatch {
                remove_audio_files: vec![jingle.clone()],
                ..BrandingPatch::default()
            },
        )
        .await
        .unwrap_err();
    assert_eq!(error.kind, AppErrorKind::Conflict);
    assert_eq!(error.i18n_key, "errors.brandingAudioInUse");
    assert!(dir.join(jingle.as_str()).is_file());

    // Clearing the intro and removing the jingle in one go is fine; the logo is cleared too.
    let updated = env
        .engine
        .branding_update(
            series.id,
            BrandingPatch {
                clear: vec![BrandingSlot::Intro, BrandingSlot::Logo],
                remove_audio_files: vec![jingle.clone()],
                ..BrandingPatch::default()
            },
        )
        .await
        .unwrap();
    let branding = updated.branding.unwrap();
    assert!(branding.intro.is_none() && branding.logo.is_none());
    assert!(branding.audio_files.is_empty());
    assert!(tree(&dir.join("branding")).is_empty(), "files deleted");

    // `Audio` is not a slot that can be cleared as a whole.
    let error = env
        .engine
        .branding_update(
            series.id,
            BrandingPatch {
                clear: vec![BrandingSlot::Audio],
                ..BrandingPatch::default()
            },
        )
        .await
        .unwrap_err();
    assert_eq!(error.kind, AppErrorKind::Validation);
}

// -------------------------------------------------------------- voices (FR-008, scenario 2)

#[tokio::test]
async fn the_voice_library_is_browsed_two_pages_with_its_cursor() {
    let env = Env::new().await;
    env.mocks.mount_elevenlabs_voice_fixtures().await;

    // No key, no listing.
    let error = env
        .engine
        .voices_list(&eleven(), None, None)
        .await
        .unwrap_err();
    assert_eq!(error.kind, AppErrorKind::ProviderNotConnected);

    env.connect_elevenlabs().await;
    let first = env.engine.voices_list(&eleven(), None, None).await.unwrap();
    let ids: Vec<&str> = first.voices.iter().map(|v| v.voice_id.as_str()).collect();
    assert_eq!(ids, ["21m00Tcm4TlvDq8ikWAM", "pNInz6obpgDQGcFmaJgB"]);
    let cursor = first.next_cursor.clone().expect("a second page");

    let second = env
        .engine
        .voices_list(&eleven(), None, Some(cursor))
        .await
        .unwrap();
    let ids: Vec<&str> = second.voices.iter().map(|v| v.voice_id.as_str()).collect();
    assert_eq!(ids, ["bare-voice-id-001", "sparse-voice-id-002"]);
    assert_eq!(second.next_cursor, None);

    // A provider without a voice library cannot be browsed.
    let error = env
        .engine
        .voices_list(&ProviderId::new("fal").unwrap(), None, None)
        .await
        .unwrap_err();
    assert_eq!(error.kind, AppErrorKind::Validation);
    assert_eq!(error.i18n_key, "errors.noVoiceLibrary");
}

#[tokio::test]
async fn a_voice_preview_shows_its_cost_first_then_leaves_an_audio_file() {
    require_ffmpeg!();
    let env = Env::new().await;
    env.connect_elevenlabs().await;
    let text = "Quoi ? Vous n'avez jamais vu un homme assumer le rose ?";
    let audio_file = make_audio(&env.imports(), "voice", 2.0, AudioFormat::Mp3);
    let audio = std::fs::read(&audio_file).unwrap();
    env.mocks
        .mount_elevenlabs_tts_ok("21m00Tcm4TlvDq8ikWAM", &audio, text)
        .await;

    // The cost is announced before anything is generated (constitution III): the catalog price
    // of the default voice model of the provider, for the characters of the text.
    let estimate = env
        .engine
        .estimate_voice_preview(&eleven(), text)
        .await
        .unwrap();
    let model = env.engine.default_model(Capability::Voice).unwrap();
    let spec = env.engine.catalog().get(&model).unwrap();
    assert_eq!(model.provider, eleven());
    let chars = u32::try_from(text.chars().count()).unwrap();
    assert_eq!(
        estimate,
        tc_catalog::estimate(spec, &tc_catalog::EstimateInput::for_chars(chars))
    );
    assert!(estimate > UsdMicros::ZERO);
    assert_eq!(
        env.mocks
            .received_count(MockProvider::ElevenLabs, "POST", "text-to-speech")
            .await,
        0,
        "estimating is free"
    );

    let preview = env
        .engine
        .voice_preview(
            &eleven(),
            "21m00Tcm4TlvDq8ikWAM",
            text,
            VoiceSettings::default(),
        )
        .await
        .unwrap();

    assert!(!preview.cached);
    assert_eq!(
        preview.cost, estimate,
        "no actual cost reported: the estimate counts"
    );
    let file = env.workspace().join(preview.audio_path.as_str());
    assert!(preview.audio_path.as_str().starts_with("previews/"));
    assert!(preview.audio_path.as_str().ends_with(".mp3"));
    assert_eq!(
        std::fs::read(&file).unwrap(),
        audio,
        "the audio of the provider"
    );

    // The same request is never paid twice: served from the cache, at no cost.
    let again = env
        .engine
        .voice_preview(
            &eleven(),
            "21m00Tcm4TlvDq8ikWAM",
            text,
            VoiceSettings::default(),
        )
        .await
        .unwrap();
    assert!(again.cached);
    assert_eq!(again.cost, UsdMicros::ZERO);
    assert_eq!(again.audio_path, preview.audio_path);
    assert_eq!(
        env.mocks
            .received_count(MockProvider::ElevenLabs, "POST", "text-to-speech")
            .await,
        1,
        "one paid call"
    );

    // No key of the provider anywhere on disk.
    secrets_audit(env.tmp.path(), &test_keys().all())
        .unwrap_or_else(|findings| panic!("keys found on disk: {findings:?}"));
}

#[tokio::test]
async fn a_voice_preview_is_checked_before_anything_is_paid() {
    let env = Env::new().await;
    let voice = "21m00Tcm4TlvDq8ikWAM";
    let settings = VoiceSettings::default();

    // No key: nothing is sent.
    let error = env
        .engine
        .voice_preview(&eleven(), voice, "Bonjour", settings)
        .await
        .unwrap_err();
    assert_eq!(error.kind, AppErrorKind::ProviderNotConnected);

    env.connect_elevenlabs().await;
    let error = env
        .engine
        .voice_preview(&eleven(), voice, "   ", settings)
        .await
        .unwrap_err();
    assert_violation(&error, "text", "text.empty");
    // A preview is short: the cost of an unattended click stays small.
    let error = env
        .engine
        .voice_preview(&eleven(), voice, &"a".repeat(501), settings)
        .await
        .unwrap_err();
    assert_violation(&error, "text", "text.tooLong");
    let error = env
        .engine
        .estimate_voice_preview(&eleven(), &"a".repeat(501))
        .await
        .unwrap_err();
    assert_violation(&error, "text", "text.tooLong");
    let error = env
        .engine
        .voice_preview(&eleven(), "", "Bonjour", settings)
        .await
        .unwrap_err();
    assert_violation(&error, "voiceId", "voiceId.empty");
    let error = env
        .engine
        .voice_preview(
            &eleven(),
            voice,
            "Bonjour",
            VoiceSettings {
                stability: 2.0,
                ..settings
            },
        )
        .await
        .unwrap_err();
    assert_violation(&error, "settings.stability", "stability.outOfRange");
    // A provider with no voice model of the catalog.
    let error = env
        .engine
        .voice_preview(&ProviderId::new("fal").unwrap(), voice, "Bonjour", settings)
        .await
        .unwrap_err();
    assert_eq!(error.kind, AppErrorKind::Validation);
    assert_eq!(error.i18n_key, "errors.noVoiceModel");

    assert_eq!(
        env.mocks
            .received_count(MockProvider::ElevenLabs, "POST", "text-to-speech")
            .await,
        0
    );
    assert!(
        !env.workspace().join("previews").exists()
            || tree(&env.workspace().join("previews")).is_empty()
    );
}

// --------------------------------------------------------------------------------- concurrency

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_edits_of_a_series_do_not_lose_one_another() {
    let env = Env::new().await;
    let series = env.mr_lonely().await;

    let mut tasks = Vec::new();
    for n in 0..8 {
        let engine = env.engine.clone();
        tasks.push(tokio::spawn(async move {
            engine
                .character_create(series.id, format!("Character {n}"), "")
                .await
                .unwrap();
        }));
    }
    for task in tasks {
        task.await.unwrap();
    }

    let stored = env.engine.series_get(series.id).await.unwrap();
    let mut names = character_names(&stored);
    names.sort();
    let expected: Vec<String> = (0..8).map(|n| format!("Character {n}")).collect();
    assert_eq!(names, expected, "every concurrent creation was kept");
}

#[tokio::test]
async fn nothing_secret_reaches_the_workspace() {
    let env = Env::new().await;
    env.connect_elevenlabs().await;
    let series = env.cast().await;
    env.engine
        .branding_import(series.id, BrandingSlot::Intro, &env.photos[5])
        .await
        .unwrap();
    secrets_audit(env.tmp.path(), &test_keys().all())
        .unwrap_or_else(|findings| panic!("keys found on disk: {findings:?}"));
}
