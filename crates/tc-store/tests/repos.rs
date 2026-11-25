//! Series and episode repositories (T016): `series.json` / `episode.json` on disk, folder layout of
//! data-model.md §1, schema versions and path safety (contracts/project-format.md rules 1-6).
//!
//! Written before the implementation: the types and functions used here are the public contract
//! of `tc_store::{SeriesRepo, EpisodeRepo, StoreError, …}`.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use tc_domain::{
    CharacterId, Episode, EpisodeId, EpisodeStage, LanguageTag, SchemaVersion, Series, SetId,
    ShotId, Timestamp, UsdMicros,
};
use tc_store::{
    EpisodeRepo, SeriesRepo, StoreError, Workspace, episode_asset_paths, folder_name,
    series_asset_paths,
};

const SERIES_JSON: &str = include_str!("../../tc-domain/tests/fixtures/series_full.json");
const EPISODE_JSON: &str = include_str!("../../tc-domain/tests/fixtures/episode_full.json");

const C1: &str = "0193b2c4-0000-7000-8000-0000000000c1";
const C2: &str = "0193b2c4-0000-7000-8000-0000000000c2";
const C3: &str = "0193b2c4-0000-7000-8000-0000000000c3";
const D1: &str = "0193b2c4-0000-7000-8000-0000000000d1";
const SHOT1: &str = "0193b2c4-0000-7000-8000-0000000000a1";
const SHOT2: &str = "0193b2c4-0000-7000-8000-0000000000a2";

struct Env {
    _tmp: tempfile::TempDir,
    ws: Workspace,
}

fn env() -> Env {
    let tmp = tempfile::tempdir().unwrap();
    let ws = Workspace::open_or_create(tmp.path().join("ws")).unwrap();
    Env { _tmp: tmp, ws }
}

fn series_fixture() -> Series {
    serde_json::from_str(SERIES_JSON).unwrap()
}

fn episode_fixture() -> Episode {
    serde_json::from_str(EPISODE_JSON).unwrap()
}

fn character(id: &str) -> CharacterId {
    id.parse().unwrap()
}

fn ts(text: &str) -> Timestamp {
    text.parse().unwrap()
}

fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap()
}

fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

fn assert_dir(path: PathBuf) {
    assert!(path.is_dir(), "missing folder {}", path.display());
}

/// A series created in the workspace, plus its episode repository.
fn with_series(env: &Env) -> (SeriesRepo<'_>, EpisodeRepo<'_>, tc_store::SeriesHandle) {
    let series_repo = SeriesRepo::new(&env.ws);
    let handle = series_repo.create(&series_fixture()).unwrap();
    (series_repo, EpisodeRepo::new(&env.ws), handle)
}

fn new_episode(series: &Series, title: &str, summary: &str, created_at: &str) -> Episode {
    let mut episode = Episode::new(
        series.id,
        title,
        "une idée",
        vec![
            series
                .characters
                .first()
                .map_or_else(CharacterId::new, |c| c.id),
        ],
        UsdMicros::from_dollars(25),
    );
    summary.clone_into(&mut episode.summary);
    episode.created_at = ts(created_at);
    episode.updated_at = ts(created_at);
    episode
}

// ================================================================================== series

#[test]
fn creating_a_series_builds_the_folder_layout_of_the_data_model() {
    let env = env();
    let repo = SeriesRepo::new(&env.ws);
    let series = series_fixture();
    let handle = repo.create(&series).unwrap();

    assert_eq!(handle.id, series.id);
    assert_eq!(handle.folder, "mr-lonely-comedy-00000001");
    assert_eq!(handle.folder, folder_name(&series.name, &series.id.short()));
    assert_eq!(handle.dir, env.ws.series_dir(&handle.folder).unwrap());
    assert!(handle.document_path().is_file());
    assert_eq!(handle.document_path(), handle.dir.join("series.json"));

    for sub in [
        "characters",
        "sets",
        "branding",
        "style",
        "music",
        "episodes",
    ] {
        assert_dir(handle.dir.join(sub));
    }
    for id in [C1, C2, C3] {
        assert_dir(handle.dir.join("characters").join(id));
        assert_dir(handle.dir.join("characters").join(id).join("voice-samples"));
    }
    assert_dir(handle.dir.join("sets").join(D1));

    // The handle knows the folders so that importers never rebuild them by hand.
    assert_eq!(
        handle.character_dir(character(C1)),
        handle.dir.join("characters").join(C1)
    );
    assert_eq!(
        handle.voice_samples_dir(character(C2)),
        handle.dir.join("characters").join(C2).join("voice-samples")
    );
    assert_eq!(
        handle.set_dir(D1.parse::<SetId>().unwrap()),
        handle.dir.join("sets").join(D1)
    );
    assert_eq!(handle.branding_dir(), handle.dir.join("branding"));
    assert_eq!(handle.style_dir(), handle.dir.join("style"));
    assert_eq!(handle.music_dir(), handle.dir.join("music"));
    assert_eq!(handle.episodes_dir(), handle.dir.join("episodes"));

    // Nothing but the document and its folders: no temporary file.
    assert_eq!(
        names(&handle.dir),
        [
            "branding",
            "characters",
            "episodes",
            "music",
            "series.json",
            "sets",
            "style"
        ]
    );
}

#[test]
fn the_series_fixture_round_trips_through_the_repository() {
    let env = env();
    let repo = SeriesRepo::new(&env.ws);
    let series = series_fixture();
    let handle = repo.create(&series).unwrap();

    assert_eq!(repo.load(&handle.folder).unwrap(), series);
    assert_eq!(repo.load_by_id(series.id).unwrap(), series);

    // Contract rule 1: indented JSON, camelCase, `schemaVersion` first, final newline.
    let text = read(&handle.document_path());
    assert!(
        text.starts_with("{\n  \"schemaVersion\": 1,\n  \"id\": \"0193b2c4-"),
        "{text}"
    );
    assert!(text.ends_with("}\n"));
    // Paths are relative to the series folder (rule 4): nothing absolute is ever written.
    assert!(!text.contains(&env.ws.root().to_string_lossy().into_owned()));
}

#[test]
fn creating_the_same_series_twice_is_refused() {
    let env = env();
    let repo = SeriesRepo::new(&env.ws);
    let series = series_fixture();
    repo.create(&series).unwrap();
    let before = read(&repo.find(series.id).unwrap().document_path());
    assert!(matches!(
        repo.create(&series),
        Err(StoreError::AlreadyExists { .. })
    ));
    assert_eq!(read(&repo.find(series.id).unwrap().document_path()), before);
}

#[test]
fn save_stamps_updated_at_and_never_renames_the_folder() {
    let env = env();
    let repo = SeriesRepo::new(&env.ws);
    let original = series_fixture();
    let handle = repo.create(&original).unwrap();

    let mut series = repo.load(&handle.folder).unwrap();
    series.name = "Un tout autre nom".to_owned();
    series.bible = "nouvelle bible".to_owned();
    let before = series.updated_at;
    let saved = repo.save(&mut series).unwrap();

    assert_eq!(
        saved.folder, handle.folder,
        "rule 6: renaming a series keeps its folder"
    );
    assert!(series.updated_at > before);
    assert!((tc_domain::now() - series.updated_at).num_seconds() < 60);
    let reloaded = repo.load(&handle.folder).unwrap();
    assert_eq!(
        reloaded, series,
        "the caller's copy carries the stamped date"
    );
    assert_eq!(reloaded.created_at, original.created_at);
    assert_eq!(reloaded.name, "Un tout autre nom");
    assert_eq!(names(&env.ws.series_root()), [handle.folder.as_str()]);
    assert!(!names(&handle.dir).iter().any(|n| n.contains(".tmp-")));
}

#[test]
fn save_creates_the_folders_of_new_characters_and_sets() {
    let env = env();
    let repo = SeriesRepo::new(&env.ws);
    let handle = repo.create(&series_fixture()).unwrap();
    let mut series = repo.load_by_id(handle.id).unwrap();
    let hero = tc_domain::Character::new("Nouveau", "un nouveau");
    let decor = tc_domain::SetLocation::new("Cuisine", "une cuisine");
    let (hero_id, decor_id) = (hero.id, decor.id);
    series.characters.push(hero);
    series.sets.push(decor);
    repo.save(&mut series).unwrap();
    assert_dir(handle.voice_samples_dir(hero_id));
    assert_dir(handle.set_dir(decor_id));
}

#[test]
fn saving_or_loading_an_unknown_series_is_not_found() {
    let env = env();
    let repo = SeriesRepo::new(&env.ws);
    let mut ghost = Series::new("Fantôme", LanguageTag::default());
    assert!(matches!(
        repo.save(&mut ghost),
        Err(StoreError::NotFound { .. })
    ));
    assert!(matches!(
        repo.load_by_id(ghost.id),
        Err(StoreError::NotFound { .. })
    ));
    assert!(matches!(
        repo.load("no-such-folder-00000000"),
        Err(StoreError::NotFound { .. })
    ));
    assert!(matches!(
        repo.find(ghost.id),
        Err(StoreError::NotFound { .. })
    ));
}

#[test]
fn folder_arguments_cannot_escape_the_series_root() {
    let env = env();
    let repo = SeriesRepo::new(&env.ws);
    for bad in ["..", "../ws", "a/b", "", "."] {
        assert!(
            matches!(repo.load(bad), Err(StoreError::InvalidPath { .. })),
            "{bad:?}"
        );
    }
}

#[test]
fn a_series_is_found_by_id_even_when_its_folder_was_renamed_by_hand() {
    let env = env();
    let repo = SeriesRepo::new(&env.ws);
    let series = series_fixture();
    let handle = repo.create(&series).unwrap();
    let other = repo
        .create(&Series::new("Autre série", LanguageTag::default()))
        .unwrap();

    fs::rename(
        &handle.dir,
        env.ws.series_root().join("renamed-by-the-user"),
    )
    .unwrap();
    let found = repo.find(series.id).unwrap();
    assert_eq!(found.folder, "renamed-by-the-user");
    assert_eq!(repo.load_by_id(series.id).unwrap(), series);
    // Another series is not confused with it.
    assert_eq!(repo.find(other.id).unwrap().folder, other.folder);
}

#[test]
fn list_gives_one_summary_per_series_sorted_by_name() {
    let env = env();
    let series_repo = SeriesRepo::new(&env.ws);
    let episodes = EpisodeRepo::new(&env.ws);
    let zebra = Series::new("Zebra show", LanguageTag::default());
    let alpha = Series::new("alpha show", LanguageTag::default());
    series_repo.create(&zebra).unwrap();
    let alpha_handle = series_repo.create(&alpha).unwrap();
    for (title, at) in [
        ("un", "2026-11-25T10:00:00Z"),
        ("deux", "2026-11-25T11:00:00Z"),
    ] {
        episodes
            .create(&alpha_handle, &new_episode(&alpha, title, "", at))
            .unwrap();
    }
    // A folder of `episodes/` without `episode.json` is not an episode.
    fs::create_dir(alpha_handle.episodes_dir().join("not-an-episode")).unwrap();

    let listing = series_repo.list().unwrap();
    assert!(listing.warnings.is_empty(), "{:?}", listing.warnings);
    let summaries: Vec<_> = listing
        .items
        .iter()
        .map(|s| (s.name.as_str(), s.episode_count))
        .collect();
    assert_eq!(summaries, [("alpha show", 2), ("Zebra show", 0)]);
    let first = &listing.items[0];
    assert_eq!(first.id, alpha.id);
    assert_eq!(first.folder, alpha_handle.folder);
    assert_eq!(first.updated_at, alpha.updated_at);
}

#[test]
fn list_skips_unreadable_folders_and_reports_them() {
    let env = env();
    let repo = SeriesRepo::new(&env.ws);
    let good = repo.create(&series_fixture()).unwrap();
    let root = env.ws.series_root();

    fs::create_dir(root.join("broken-json-00000000")).unwrap();
    fs::write(root.join("broken-json-00000000/series.json"), "{ not json").unwrap();
    fs::create_dir(root.join("no-document-11111111")).unwrap();
    fs::create_dir(root.join("from-the-future-22222222")).unwrap();
    fs::write(
        root.join("from-the-future-22222222/series.json"),
        SERIES_JSON.replacen("\"schemaVersion\": 1", "\"schemaVersion\": 7", 1),
    )
    .unwrap();
    fs::write(root.join("stray-file.txt"), "ignored").unwrap();
    // Hidden folders (`.git`, `.Trash`…) are not series and not worth a warning.
    fs::create_dir(root.join(".hidden")).unwrap();

    let listing = repo.list().unwrap();
    let ids: Vec<_> = listing.items.iter().map(|s| s.folder.as_str()).collect();
    assert_eq!(ids, [good.folder.as_str()]);
    let warned: Vec<_> = listing.warnings.iter().map(|w| w.folder.as_str()).collect();
    assert_eq!(
        warned,
        [
            "broken-json-00000000",
            "from-the-future-22222222",
            "no-document-11111111"
        ]
    );
    assert!(listing.warnings.iter().all(|w| !w.message.is_empty()));
}

#[test]
fn a_newer_schema_version_is_refused_and_the_file_is_never_touched() {
    let env = env();
    let repo = SeriesRepo::new(&env.ws);
    let series = series_fixture();
    let handle = repo.create(&series).unwrap();
    let newer = SERIES_JSON.replacen("\"schemaVersion\": 1", "\"schemaVersion\": 2", 1);
    fs::write(handle.document_path(), &newer).unwrap();

    assert!(matches!(
        repo.load(&handle.folder),
        Err(StoreError::UnsupportedSchema { found: 2, .. })
    ));
    assert!(matches!(
        repo.load_by_id(series.id),
        Err(StoreError::UnsupportedSchema { found: 2, .. })
    ));
    // Saving must not overwrite a document written by a newer version either.
    let mut copy = series.clone();
    assert!(matches!(
        repo.save(&mut copy),
        Err(StoreError::UnsupportedSchema { found: 2, .. })
    ));
    assert_eq!(read(&handle.document_path()), newer);
    assert_eq!(
        names(&handle.dir)
            .iter()
            .filter(|n| n.contains(".bak") || n.contains(".tmp"))
            .count(),
        0
    );
}

#[test]
fn an_older_schema_is_migrated_in_memory_and_backed_up_before_the_rewrite() {
    let env = env();
    let repo = SeriesRepo::new(&env.ws);
    let handle = repo.create(&series_fixture()).unwrap();
    // No version below 1 ever shipped: v0 exercises the generic upgrade path.
    let old = SERIES_JSON.replacen("\"schemaVersion\": 1", "\"schemaVersion\": 0", 1);
    fs::write(handle.document_path(), &old).unwrap();
    let backup = handle.dir.join("series.json.bak-v0");

    let mut series = repo.load(&handle.folder).unwrap();
    assert_eq!(series.schema_version, SchemaVersion::CURRENT);
    assert_eq!(series, series_fixture());
    assert_eq!(
        read(&handle.document_path()),
        old,
        "loading never rewrites the file"
    );
    assert!(!backup.exists());

    repo.save(&mut series).unwrap();
    assert_eq!(
        read(&backup),
        old,
        "the backup is the original file, byte for byte"
    );
    assert!(read(&handle.document_path()).contains("\"schemaVersion\": 1"));
    assert_eq!(repo.load(&handle.folder).unwrap(), series);

    // Later saves leave the first backup alone.
    series.bible = "changed again".to_owned();
    repo.save(&mut series).unwrap();
    assert_eq!(read(&backup), old);
    assert_eq!(
        names(&handle.dir)
            .iter()
            .filter(|n| n.contains(".bak"))
            .count(),
        1
    );
}

#[test]
fn asset_paths_leaving_the_series_folder_fail_to_load_with_invalid_path() {
    let env = env();
    let repo = SeriesRepo::new(&env.ws);
    let handle = repo.create(&series_fixture()).unwrap();
    for bad in [
        "../../etc/passwd",
        "/etc/passwd",
        "..",
        "C:\\Windows\\x.png",
        "a/../../b.png",
    ] {
        let mut doc: Value = serde_json::from_str(SERIES_JSON).unwrap();
        doc["characters"][0]["referenceImages"][0] = json!(bad);
        fs::write(
            handle.document_path(),
            serde_json::to_string_pretty(&doc).unwrap(),
        )
        .unwrap();
        assert!(
            matches!(
                repo.load(&handle.folder),
                Err(StoreError::InvalidPath { .. })
            ),
            "{bad:?}"
        );
    }
}

#[cfg(unix)]
#[test]
fn a_symbolic_link_leaving_the_workspace_fails_to_load_with_invalid_path() {
    let env = env();
    let repo = SeriesRepo::new(&env.ws);
    let handle = repo.create(&series_fixture()).unwrap();
    let outside = env._tmp.path().join("outside.png");
    fs::write(&outside, b"secret").unwrap();
    let link = handle.character_dir(character(C1)).join("ref-01.png");
    std::os::unix::fs::symlink(&outside, &link).unwrap();
    assert!(matches!(
        repo.load(&handle.folder),
        Err(StoreError::InvalidPath { .. })
    ));

    // A link that stays inside the workspace is fine.
    fs::remove_file(&link).unwrap();
    let inside = handle.style_dir().join("style-01.png");
    fs::write(&inside, b"png").unwrap();
    std::os::unix::fs::symlink(&inside, &link).unwrap();
    assert!(repo.load(&handle.folder).is_ok());
}

#[test]
fn corrupt_json_is_a_parse_error_naming_the_file() {
    let env = env();
    let repo = SeriesRepo::new(&env.ws);
    let handle = repo.create(&series_fixture()).unwrap();
    fs::write(
        handle.document_path(),
        "{\n  \"schemaVersion\": 1,\n  oops\n}",
    )
    .unwrap();
    match repo.load(&handle.folder) {
        Err(StoreError::Parse { path, .. }) => assert_eq!(path, handle.document_path()),
        other => panic!("expected Parse, got {other:?}"),
    }
}

// =================================================================================== episodes

#[test]
fn creating_an_episode_builds_its_folders() {
    let env = env();
    let (_, episodes, series) = with_series(&env);
    let episode = episode_fixture();
    let handle = episodes.create(&series, &episode).unwrap();

    assert_eq!(handle.folder, "le-telephone-rose-3c4d5e6f");
    assert_eq!(
        handle.folder,
        folder_name(&episode.title, &episode.id.short())
    );
    assert_eq!(
        handle.dir,
        env.ws.episode_dir(&series.folder, &handle.folder).unwrap()
    );
    assert_eq!(handle.document_path(), handle.dir.join("episode.json"));
    assert!(handle.document_path().is_file());
    for sub in ["takes", "media", "render", "exports"] {
        assert_dir(handle.dir.join(sub));
    }
    for shot in [SHOT1, SHOT2] {
        assert_dir(handle.dir.join("takes").join(shot));
        assert_eq!(
            handle.takes_dir(shot.parse::<ShotId>().unwrap()),
            handle.dir.join("takes").join(shot)
        );
    }
    assert_eq!(handle.media_dir(), handle.dir.join("media"));
    assert_eq!(handle.render_dir(), handle.dir.join("render"));
    assert_eq!(handle.exports_dir(), handle.dir.join("exports"));
    assert_eq!(
        names(&handle.dir),
        ["episode.json", "exports", "media", "render", "takes"]
    );
}

#[test]
fn the_episode_fixture_round_trips_through_the_repository() {
    let env = env();
    let (_, episodes, series) = with_series(&env);
    let episode = episode_fixture();
    let handle = episodes.create(&series, &episode).unwrap();

    assert_eq!(episodes.load(&series, &handle.folder).unwrap(), episode);
    assert_eq!(episodes.load_by_id(&series, episode.id).unwrap(), episode);
    assert_eq!(
        episodes.find(&series, episode.id).unwrap().folder,
        handle.folder
    );
    let text = read(&handle.document_path());
    assert!(text.starts_with("{\n  \"schemaVersion\": 1,\n  \"id\": \"0193b2c4-"));
    assert!(text.ends_with("}\n"));
}

#[test]
fn an_episode_of_another_series_is_refused() {
    let env = env();
    let (series_repo, episodes, series) = with_series(&env);
    let other = series_repo
        .create(&Series::new("Autre", LanguageTag::default()))
        .unwrap();
    let episode = episode_fixture();
    assert!(matches!(
        episodes.create(&other, &episode),
        Err(StoreError::SeriesMismatch { .. })
    ));
    assert!(episodes.list(&other).unwrap().items.is_empty());
    episodes.create(&series, &episode).unwrap();
    assert!(matches!(
        episodes.save(&other, &mut episode.clone()),
        Err(StoreError::SeriesMismatch { .. })
    ));
}

#[test]
fn creating_the_same_episode_twice_is_refused() {
    let env = env();
    let (_, episodes, series) = with_series(&env);
    episodes.create(&series, &episode_fixture()).unwrap();
    assert!(matches!(
        episodes.create(&series, &episode_fixture()),
        Err(StoreError::AlreadyExists { .. })
    ));
}

#[test]
fn save_stamps_updated_at_keeps_the_folder_and_prepares_new_shot_folders() {
    let env = env();
    let (_, episodes, series) = with_series(&env);
    let original = episode_fixture();
    let handle = episodes.create(&series, &original).unwrap();

    let mut episode = episodes.load(&series, &handle.folder).unwrap();
    episode.title = "Un nouveau titre".to_owned();
    episode.stage = EpisodeStage::ScriptValidated;
    let new_shot = tc_domain::Shot::new("un nouveau plan", tc_domain::Framing::Wide);
    let new_shot_id = new_shot.id;
    episode.script.as_mut().unwrap().shots.push(new_shot);
    let before = episode.updated_at;
    let saved = episodes.save(&series, &mut episode).unwrap();

    assert_eq!(saved.folder, handle.folder);
    assert!(episode.updated_at > before);
    assert_eq!(episodes.load(&series, &handle.folder).unwrap(), episode);
    assert_eq!(episode.created_at, original.created_at);
    assert_dir(handle.takes_dir(new_shot_id));
    assert_eq!(names(&series.episodes_dir()), [handle.folder.as_str()]);
    assert!(!names(&handle.dir).iter().any(|n| n.contains(".tmp-")));
}

#[test]
fn saving_an_unknown_episode_is_not_found() {
    let env = env();
    let (_, episodes, series) = with_series(&env);
    let mut ghost = episode_fixture();
    ghost.id = EpisodeId::new();
    assert!(matches!(
        episodes.save(&series, &mut ghost),
        Err(StoreError::NotFound { .. })
    ));
    assert!(matches!(
        episodes.load_by_id(&series, ghost.id),
        Err(StoreError::NotFound { .. })
    ));
    assert!(matches!(
        episodes.load(&series, "nope-00000000"),
        Err(StoreError::NotFound { .. })
    ));
    assert!(matches!(
        episodes.load(&series, "../x"),
        Err(StoreError::InvalidPath { .. })
    ));
}

#[test]
fn list_returns_episode_summaries_oldest_first_and_reports_unreadable_ones() {
    let env = env();
    let (_, episodes, series) = with_series(&env);
    let base = series_fixture();
    let late = new_episode(&base, "Troisième", "s3", "2026-11-25T12:00:00Z");
    let early = new_episode(&base, "Premier", "s1", "2026-11-25T10:00:00Z");
    let mid = new_episode(&base, "Deuxième", "s2", "2026-11-25T11:00:00Z");
    for episode in [&late, &early, &mid] {
        episodes.create(&series, episode).unwrap();
    }
    fs::create_dir(series.episodes_dir().join("broken-99999999")).unwrap();
    fs::write(
        series.episodes_dir().join("broken-99999999/episode.json"),
        "[]",
    )
    .unwrap();

    let listing = episodes.list(&series).unwrap();
    let titles: Vec<_> = listing.items.iter().map(|e| e.title.as_str()).collect();
    assert_eq!(titles, ["Premier", "Deuxième", "Troisième"]);
    let first = &listing.items[0];
    assert_eq!(first.id, early.id);
    assert_eq!(first.folder, folder_name("Premier", &early.id.short()));
    assert_eq!(first.stage, EpisodeStage::Idea);
    assert_eq!(first.summary, "s1");
    assert_eq!(first.created_at, early.created_at);
    assert_eq!(first.updated_at, early.updated_at);
    assert_eq!(listing.warnings.len(), 1);
    assert_eq!(listing.warnings[0].folder, "broken-99999999");
}

#[test]
fn recent_summaries_are_the_latest_non_blank_ones_newest_first() {
    let env = env();
    let (_, episodes, series) = with_series(&env);
    let base = series_fixture();
    for (title, summary, at) in [
        ("e1", "premier résumé", "2026-11-20T10:00:00Z"),
        ("e2", "deuxième résumé", "2026-11-21T10:00:00Z"),
        ("e3", "", "2026-11-22T10:00:00Z"),
        ("e4", "quatrième résumé", "2026-11-23T10:00:00Z"),
        ("e5", "   ", "2026-11-24T10:00:00Z"),
    ] {
        episodes
            .create(&series, &new_episode(&base, title, summary, at))
            .unwrap();
    }
    assert_eq!(
        episodes.recent_summaries(&series, 2).unwrap(),
        ["quatrième résumé", "deuxième résumé"]
    );
    assert_eq!(
        episodes.recent_summaries(&series, 10).unwrap(),
        ["quatrième résumé", "deuxième résumé", "premier résumé"]
    );
    assert!(episodes.recent_summaries(&series, 0).unwrap().is_empty());
}

#[test]
fn recent_summaries_of_a_series_without_episodes_is_empty() {
    let env = env();
    let (_, episodes, series) = with_series(&env);
    assert!(episodes.recent_summaries(&series, 10).unwrap().is_empty());
}

#[test]
fn a_take_file_leaving_the_episode_folder_fails_to_load_with_invalid_path() {
    let env = env();
    let (_, episodes, series) = with_series(&env);
    let handle = episodes.create(&series, &episode_fixture()).unwrap();
    for bad in [
        "../../etc/passwd",
        "/etc/passwd",
        "takes/../../x.mp3",
        "C:\\x.mp3",
        "takes//x.mp3",
    ] {
        let mut doc: Value = serde_json::from_str(EPISODE_JSON).unwrap();
        doc["script"]["shots"][0]["takes"]["voice"][0]["file"] = json!(bad);
        fs::write(
            handle.document_path(),
            serde_json::to_string_pretty(&doc).unwrap(),
        )
        .unwrap();
        assert!(
            matches!(
                episodes.load(&series, &handle.folder),
                Err(StoreError::InvalidPath { .. })
            ),
            "{bad:?}"
        );
        assert!(matches!(
            episodes.load_by_id(&series, handle.id),
            Err(StoreError::InvalidPath { .. })
        ));
        // The broken episode is skipped by the listing, with a warning.
        let listing = episodes.list(&series).unwrap();
        assert!(listing.items.is_empty());
        assert_eq!(listing.warnings.len(), 1);
    }
}

#[cfg(unix)]
#[test]
fn a_take_symlink_leaving_the_workspace_fails_to_load_with_invalid_path() {
    let env = env();
    let (_, episodes, series) = with_series(&env);
    let handle = episodes.create(&series, &episode_fixture()).unwrap();
    let outside = env._tmp.path().join("secret.mp3");
    fs::write(&outside, b"secret").unwrap();
    let take =
        "takes/0193b2c4-0000-7000-8000-0000000000a1/voice-0193b2c4-0000-7000-8000-0000000001a1.mp3";
    std::os::unix::fs::symlink(&outside, handle.dir.join(take)).unwrap();
    assert!(matches!(
        episodes.load(&series, &handle.folder),
        Err(StoreError::InvalidPath { .. })
    ));
}

#[test]
fn episode_schema_versions_follow_the_same_rules() {
    let env = env();
    let (_, episodes, series) = with_series(&env);
    let episode = episode_fixture();
    let handle = episodes.create(&series, &episode).unwrap();

    // Newer: refused, untouched.
    let newer = EPISODE_JSON.replacen("\"schemaVersion\": 1", "\"schemaVersion\": 9", 1);
    fs::write(handle.document_path(), &newer).unwrap();
    assert!(matches!(
        episodes.load(&series, &handle.folder),
        Err(StoreError::UnsupportedSchema { found: 9, .. })
    ));
    assert!(matches!(
        episodes.save(&series, &mut episode.clone()),
        Err(StoreError::UnsupportedSchema { found: 9, .. })
    ));
    assert_eq!(read(&handle.document_path()), newer);

    // Older: migrated in memory, backed up on the next save.
    let old = EPISODE_JSON.replacen("\"schemaVersion\": 1", "\"schemaVersion\": 0", 1);
    fs::write(handle.document_path(), &old).unwrap();
    let mut loaded = episodes.load(&series, &handle.folder).unwrap();
    assert_eq!(loaded, episode);
    assert_eq!(read(&handle.document_path()), old);
    episodes.save(&series, &mut loaded).unwrap();
    assert_eq!(read(&handle.dir.join("episode.json.bak-v0")), old);
    assert_eq!(episodes.load(&series, &handle.folder).unwrap(), loaded);
}

#[test]
fn episode_listing_in_one_series_never_shows_another_series_episodes() {
    let env = env();
    let (series_repo, episodes, series) = with_series(&env);
    let other_series = Series::new("Autre", LanguageTag::default());
    let other = series_repo.create(&other_series).unwrap();
    episodes.create(&series, &episode_fixture()).unwrap();
    episodes
        .create(
            &other,
            &new_episode(&other_series, "Ailleurs", "", "2026-11-25T10:00:00Z"),
        )
        .unwrap();
    assert_eq!(episodes.list(&series).unwrap().items.len(), 1);
    assert_eq!(episodes.list(&other).unwrap().items.len(), 1);
    assert_eq!(
        series_repo
            .list()
            .unwrap()
            .items
            .iter()
            .map(|s| s.episode_count)
            .sum::<usize>(),
        2
    );
}

// ============================================================================= asset enumeration

/// Every string of a JSON tree that looks like a media file name.
fn media_strings(value: &Value, out: &mut BTreeSet<String>) {
    const EXTENSIONS: [&str; 10] = [
        "png", "jpg", "jpeg", "webp", "mp3", "wav", "m4a", "mp4", "mov", "webm",
    ];
    match value {
        Value::String(s) => {
            if s.rsplit_once('.')
                .is_some_and(|(_, ext)| EXTENSIONS.contains(&ext))
            {
                out.insert(s.clone());
            }
        }
        Value::Array(items) => items.iter().for_each(|v| media_strings(v, out)),
        Value::Object(map) => map.values().for_each(|v| media_strings(v, out)),
        _ => {}
    }
}

fn collected<'a>(paths: impl IntoIterator<Item = &'a tc_domain::AssetPath>) -> BTreeSet<String> {
    paths.into_iter().map(|p| p.as_str().to_owned()).collect()
}

#[test]
fn the_asset_enumeration_covers_every_path_of_the_full_fixtures() {
    // The load-time path check only sees what these functions return: a path field added to the
    // domain types without being listed would escape it. The fixtures hold every kind of path.
    let mut expected = BTreeSet::new();
    media_strings(&serde_json::from_str(SERIES_JSON).unwrap(), &mut expected);
    assert!(expected.len() >= 13, "{expected:?}");
    assert_eq!(collected(series_asset_paths(&series_fixture())), expected);

    let mut expected = BTreeSet::new();
    media_strings(&serde_json::from_str(EPISODE_JSON).unwrap(), &mut expected);
    assert!(expected.len() >= 5, "{expected:?}");
    assert_eq!(collected(episode_asset_paths(&episode_fixture())), expected);
}
