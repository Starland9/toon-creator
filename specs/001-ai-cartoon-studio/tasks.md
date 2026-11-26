---
description: "Tâches d'implémentation — Studio de dessins animés IA pour TikTok"
---

# Tasks: Studio de dessins animés IA pour TikTok

**Input**: documents de `specs/001-ai-cartoon-studio/` — [plan.md](./plan.md), [spec.md](./spec.md),
[data-model.md](./data-model.md), [research.md](./research.md), [contracts/](./contracts/),
[quickstart.md](./quickstart.md), et la constitution `.specify/memory/constitution.md`.

**Tests**: OBLIGATOIRES (constitution IV, TDD). Dans chaque tâche, écrire d'abord les tests
indiqués, les voir échouer, puis implémenter. **Aucun test ne doit appeler un vrai service** :
wiremock + fixtures uniquement.

**Règles pour chaque tâche (agents)** :
- Lire la constitution, plan.md, data-model.md et le contrat cité avant de coder.
- Avant de rendre la main : `cargo fmt -p <crate touché>` (jamais `--all`), `cargo clippy -p <crate touché> --all-targets -- -D warnings`,
  `cargo test -p <crate touché>` (et `pnpm -C app typecheck && pnpm -C app lint && pnpm -C app test`
  si `app/` est touché) DOIVENT passer. Ne pas lancer les commandes sur tout le workspace (plusieurs
  agents partagent `target/` ; l'orchestrateur fait les vérifications globales aux checkpoints).
- **Les agents ne lancent AUCUNE commande git.** Ils renvoient la liste exacte des fichiers créés
  ou modifiés par tâche ; l'orchestrateur coche la tâche et fait un commit local par tâche
  (`<type>(<scope>): <résumé> [T0xx]`). Jamais de `push`. Jamais de clé réelle.
- Fichiers partagés (`Cargo.toml` racine, `app/package.json`, `app/src/bindings.ts`,
  `app/src/i18n/*.json`, `mod`/`lib.rs`) : modifications minimales et additives uniquement.
- Rust : `. "$HOME/.cargo/env"` avant toute commande cargo.
- Les noms de modèles d'IA ne sont JAMAIS écrits en dur dans le code : ils viennent du catalogue.

## Format: `[ID] [P?] [Story] Description`

- **[P]** : parallélisable (fichiers différents, aucune dépendance sur une tâche non terminée)
- **[USn]** : récit utilisateur de spec.md

---

## Phase 1: Setup (infrastructure partagée)

**Purpose**: espace de travail Cargo, application Tauri, outillage.

- [X] T001 Créer le workspace Cargo racine : `Cargo.toml` (resolver 3, édition 2024, membres `crates/*` et `app/src-tauri`, `[workspace.dependencies]` avec les versions de research.md §R1, `[workspace.lints]` : `unsafe_code = "forbid"`, clippy `all = deny`), `rust-toolchain.toml` (stable), `deny.toml` (licences autorisées de plan.md), et `catalog/models.json` = copie de `specs/001-ai-cartoon-studio/contracts/catalog.example.json`
- [X] T002 Créer les crates vides qui compilent, chacune avec `src/lib.rs` (ou `src/main.rs`) et un test trivial : `crates/tc-domain`, `crates/tc-catalog`, `crates/tc-secrets`, `crates/tc-providers`, `crates/tc-store`, `crates/tc-engine`, `crates/tc-render`, `crates/tc-testkit`, `crates/tc-cli` (binaire `toon`) ; dépendances internes acycliques selon plan.md « Structure Decision » ; `cargo test --workspace` passe
- [X] T003 Créer l'application Tauri 2 dans `app/` : Vite 8 + React 19 + TypeScript `~6.0.3` strict + react-router 7 (`app/package.json`, `app/vite.config.ts`, `app/tsconfig.json`, `app/index.html`, `app/src/main.tsx`, `app/src/App.tsx`), shell Rust `app/src-tauri/` (crate `toon-creator-app`, `tauri.conf.json` avec identifiant `app.toon-creator`, fenêtre 1440×900, `capabilities/default.json`), versions de research.md §R1 ; `pnpm -C app install` et `cargo check -p toon-creator-app` passent
- [X] T004 [P] Outillage frontend dans `app/` : Tailwind 4 + shadcn/ui (thème sombre pro, `app/src/components/ui/`), Biome (lint + format, `app/biome.json`), Vitest + Testing Library (`app/vitest.config.ts`, `app/tests/setup.ts`), scripts `typecheck`, `lint`, `test` dans `app/package.json`
- [X] T005 [P] Générateur de médias factices dans `crates/tc-testkit/src/media.rs` : fonctions qui produisent via ffmpeg `lavfi` une vidéo MP4 (testsrc, durée/taille paramétrables, avec ou sans son), un MP3/WAV (sine, durée paramétrable) et un PNG (couleur unie, taille paramétrable) dans un dossier temporaire ; test qui vérifie les fichiers avec ffprobe

---

## Phase 2: Foundational (prérequis bloquants)

**Purpose**: types du domaine, catalogue, secrets, HTTP, stockage, file de jobs. ⚠️ Aucun récit ne commence avant la fin de cette phase.

- [X] T006 [P] Types transverses dans `crates/tc-domain/src/{ids.rs,money.rs,common.rs}` : newtypes UUID v7 (SeriesId, CharacterId, SetId, EpisodeId, ShotId, TakeId, JobId), `UsdMicros` (data-model.md §2 `UsdMicros` : i64, opérations vérifiées, affichage `$12.34`), `Capability`, `ProviderId` (data-model.md §2 `ProviderId` motif `[a-z0-9-]+`), `ModelRef`, `Fingerprint`, `AssetPath` (data-model.md §2 `AssetPath` : relatif, sans `..`), `LanguageTag`, `SchemaVersion` ; sérialisation camelCase ; tests unitaires de validation
- [X] T007 [P] Séries dans `crates/tc-domain/src/series.rs` : `Series` (data-model.md `Series.name`, `Series.style`, `Series.bible`, `Series.characters`, `Series.sets`, `Series.branding`), `Character` (`Character.name`, `Character.description`, `Character.referenceImages`, `Character.voice`), `VoiceAssignment`/`VoiceSettings` (bornes de data-model.md §4), `SetLocation` (`SetLocation.name`, `SetLocation.referenceImages`), `Branding` + `AudioClip` (data-model.md `Branding.logo`, `Branding.intro`, `Branding.endCard`, `AudioClip` : `0 ≤ inS < outS`) ; fonction `validate()` renvoyant toutes les violations ; tests (noms uniques insensibles à la casse, bornes)
- [X] T008 Épisodes dans `crates/tc-domain/src/{episode.rs,stage.rs,take.rs,edit.rs}` : `Episode` (data-model.md `Episode.title`, `Episode.idea`, `Episode.targetDuration`, `Episode.cast`, `Episode.budgetCap`), `Script`, `Shot` (`Shot.visualDescription`, `Shot.framing`, `Shot.setId`, `Shot.charactersPresent`, `Shot.line`, `Shot.plannedDurationS`, `Shot.trim`, `Shot.sfx`), `Line` (`Line.text` 1–400), `Take`, `MediaMeta`, `WordTiming`, `EditDecisions` (défauts de data-model.md §5), `Publication` (`Publication.caption` ≤ 2200, `Publication.hashtags` ≤ 10) ; machine à états `EpisodeStage` avec `fn transition(&self, action) -> Result<EpisodeStage, StageError>` et les règles de data-model.md §5 ; tests exhaustifs des transitions autorisées/interdites
- [X] T009 [P] Réglages dans `crates/tc-domain/src/settings.rs` : `AppSettings` (data-model.md §3 `AppSettings.*`, défaut budget 25 000 000, `maxConcurrentJobsPerProvider` 3), `ProviderSettings`, `ConnectionStatus` ; tests des défauts
- [X] T010 [P] Catalogue dans `crates/tc-catalog/src/{model.rs,load.rs}` : types conformes à `contracts/catalog.schema.json` (`ModelSpec`, `Pricing` 6 variantes, `ModelLimits`, `paramMap`, `outputPath`, `stripAudio`), chargement du catalogue embarqué (`include_str!("../../../catalog/models.json")`) + fusion de `<workspace>/catalog.override.json`, validation par entrée (entrée invalide ignorée → `Vec<CatalogWarning>`), résolution des `defaults` ; tests : catalogue embarqué valide, entrée invalide ignorée, surcharge qui remplace un modèle
- [X] T011 Estimation des coûts dans `crates/tc-catalog/src/estimate.rs` : `fn estimate(spec: &ModelSpec, input: &EstimateInput) -> UsdMicros` (secondes, résolution, nb d'images de référence, caractères, tokens, minutes) pour chaque variante de `Pricing` (`minBilledSeconds`, `roundUpToMinute`, `usdMicrosPerReferenceImage`, `includedSeconds`…), arrondi au micro-dollar supérieur ; tests table par variante avec les prix de `catalog/models.json`
- [X] T012 [P] Secrets dans `crates/tc-secrets/src/lib.rs` : trait `SecretStore { get, set, delete }` avec `secrecy::SecretString`, `KeyringStore` (service `toon-creator`, compte = providerId, crate keyring selon research.md §R1), `MemoryStore`, `fn from_env()` (`TOON_SECRET_STORE=memory` + `TOON_TEST_KEY_<PROVIDER>`) ; `Debug` masqué ; tests sur `MemoryStore`, test `KeyringStore` en `#[ignore]`
- [X] T013 [P] Client HTTP et erreurs dans `crates/tc-providers/src/{http.rs,error.rs,redact.rs}` : `HttpClient` (reqwest rustls, délais connexion 10 s / requête configurable, User-Agent `toon-creator/<version>`), `ProviderError`/`ProviderErrorKind` (contracts/provider-adapter.md §2, distinction `Transient` avant envoi / `Ambiguous` après envoi), masquage des secrets dans tout message (en-têtes `Authorization`, `xi-api-key`, motifs de clés) ; tests wiremock : délai dépassé après envoi → `Ambiguous`, connexion refusée → `Transient`, message masqué
- [X] T014 Interface fournisseurs dans `crates/tc-providers/src/{types.rs,adapter.rs,params.rs,registry.rs}` : `GenRequest` et sous-requêtes, `LocalFile`, `MediaPayload`, `GenOutput`, `Submission`, `RemoteHandle`, `PollOutcome`, `CallCtx`, traits `ProviderAdapter`, `VoiceLibrary`, `UploadCache` (contracts/provider-adapter.md §1), construction du corps JSON depuis `ModelSpec.defaults` + `paramMap` (suffixes `:int`/`:string`, `null` = non supporté), extraction du média via `outputPath` ; `ProviderRegistry` ; `FakeAdapter` configurable (réponses scriptées, compteurs d'appels) exporté sous feature `testing` ; tests de `params.rs` pour Kling 4.0, Seedance 2.5, Wan 3.0 (entrées du catalogue)
- [X] T015 [P] Workspace et fichiers dans `crates/tc-store/src/{workspace.rs,atomic.rs,paths.rs,settings.rs}` : création du workspace (défaut `~/ToonCreator` via `directories`), verrou `workspace.lock` (contracts/project-format.md règle 8), écriture atomique (règle 2), résolution sûre des `AssetPath` (règle 4), slugs (règle 6), lecture/écriture `settings.json` ; tests (tempdir)
- [X] T016 Séries/épisodes sur disque dans `crates/tc-store/src/{series_repo.rs,episode_repo.rs,import.rs}` : lecture/écriture `series.json`/`episode.json` avec `schemaVersion` (contracts/project-format.md règle 3 : version supérieure → `UnsupportedSchema`, fichier intact), liste des séries/épisodes, import de médias (règle 5 : signature réelle, PNG/JPG/WebP/MP3/WAV/M4A, tailles max de data-model.md `Character.referenceImages`), dossiers de data-model.md §1 ; tests (dont aller-retour JSON identique à l'exemple de project-format.md)
- [X] T017 [P] SQLite dans `crates/tc-store/src/db/{mod.rs,migrations.rs,jobs.rs,ledger.rs,cache.rs,uploads.rs}` : rusqlite (bundled), migrations versionnées, tables `jobs`, `ledger`, `cache` (data-model.md §6) et `uploads` (`blake3 PK, provider, url, expires_at`), dépôts typés (insert/update état/requêtes par épisode et par état) ; tests en base temporaire
- [X] T018 [P] Sonde médias dans `crates/tc-render/src/probe.rs` : `ffmpeg_locate(settings)` (PATH ou `AppSettings.ffmpegPath`), vérification version ≥ 6 et présence du filtre `ass`, `probe(path) -> MediaMeta` (durée, dimensions, flux audio/vidéo) via `ffprobe -print_format json` ; tests sur les médias de `tc-testkit` (T005)
- [X] T019 Kit de test dans `crates/tc-testkit/src/{mock.rs,fixtures.rs,builders.rs,audit.rs}` : démarrage de faux serveurs wiremock par fournisseur, montage de fixtures JSON/binaires depuis `crates/tc-providers/tests/fixtures/<provider>/`, constructeurs d'une série « Mr Lonely Comedy » de test (2 personnages, 1 décor, habillage) et d'épisodes à chaque étape, `secrets_audit(dir, needles)` qui échoue si une valeur de clé de test apparaît dans un fichier (SC-006) ; tests
- [X] T020 Noyau du moteur dans `crates/tc-engine/src/{lib.rs,engine.rs,events.rs,error.rs}` : `Engine` (store, base SQLite, secrets, catalogue, registre, `EventSink` trait), `EngineEvent` (job mis à jour, épisode mis à jour, budget bloqué, progression rendu), `AppError` sérialisable (contracts/tauri-commands.md : `kind`, `message`, `i18nKey`, `params`) avec conversions depuis les erreurs des crates ; verrou par épisode ; tests
- [X] T021 [P] Empreintes et cache dans `crates/tc-engine/src/cache.rs` : empreinte BLAKE3 du JSON canonique (data-model.md §6 « Empreinte » : contenu des fichiers, jamais leurs chemins), recherche/insertion dans `cache`, création d'une `Take` `CacheHit` (copie du fichier, coût 0) ; tests (même requête ⇒ même empreinte, chemin différent même contenu ⇒ même empreinte)
- [X] T022 [P] Budget dans `crates/tc-engine/src/budget.rs` : `spent`, `reserved`, `check(ep, estimate)` → `BudgetExceeded { cap, spent, reserved, estimate }` et `raise_budget` (data-model.md §7) ; tests aux bornes (égalité autorisée, dépassement d'un micro-dollar refusé)
- [X] T023 File de travaux dans `crates/tc-engine/src/jobs/{queue.rs,worker.rs,recovery.rs,download.rs}` : `enqueue` (estimation → budget → cache → insertion `queued`), workers tokio avec sémaphore par fournisseur (`maxConcurrentJobsPerProvider`), cycle `submitting → submitted → running → downloading → succeeded` (data-model.md §6 « Transitions »), relances exponentielles (max 4) pour `Transient`/`RateLimited`, `Ambiguous` → `needs_attention`, annulation, polling 2 s puis 5 s, délai max `limits.maxWaitS`, téléchargement atomique (contracts/provider-adapter.md §6), écriture ledger + cache + `Take` à la réussite, reprise au démarrage (jamais de ré-soumission d'un job ayant `remote_json`) ; tests avec `FakeAdapter` : succès, transitoire puis succès, ambigu, annulation, reprise après « redémarrage » (nouvel `Engine` sur le même workspace : compteur de `submit` inchangé)
- [X] T024 Shell Tauri dans `app/src-tauri/src/{lib.rs,main.rs,state.rs,error.rs,events.rs,commands/mod.rs}` : création de l'`Engine` au démarrage (workspace des réglages, `SecretStore::from_env`), pont `EngineEvent` → événements `job://updated`, `episode://updated`, `budget://blocked`, `render://*` (contracts/tauri-commands.md « Événements »), liaisons TypeScript par tauri-specta épinglé (research.md §R1 : export en debug vers `app/src/bindings.ts`, `UsdMicros` exporté en `number`), **serveur média local** `app/src-tauri/src/media_server.rs` (axum + tower-http, `127.0.0.1:0`, jeton aléatoire dans le chemin, requêtes `Range`, lecture seule limitée au workspace, CSP `media-src`/`img-src` ; research.md §R8) + commande `media_base_url`, polices `app/src-tauri/resources/fonts/` (Luckiest Guy Apache-2.0 + Montserrat OFL, avec licences, téléchargées depuis google/fonts) ; commande `doctor` ; tests Rust (serveur : 206 sur requête Range, 403 hors workspace, 404 sans jeton)
- [X] T025 Coquille de l'interface dans `app/src/{App.tsx,router.tsx,lib/ipc.ts,lib/events.ts,lib/money.ts,lib/media.ts,i18n/index.ts,i18n/fr.json,i18n/en.json,components/AppShell.tsx,components/JobsDrawer.tsx,components/CostBadge.tsx,components/BudgetMeter.tsx}` : mise en page (barre latérale Séries / Réglages / Dépenses, tiroir des travaux), routes, i18next (FR défaut, EN), TanStack Query + enveloppes typées des commandes, hook d'écoute des événements qui invalide les requêtes, format monétaire ; tests Vitest (IPC simulé)

**Checkpoint**: fondations prêtes — les récits peuvent commencer.

---

## Phase 3: User Story 1 — Connecter ses services d'IA (Priority: P1) 🎯 MVP

**Goal**: coller une clé, la vérifier, choisir un modèle par étape ; aucune clé hors du trousseau.

**Independent Test**: quickstart.md §3 ligne US1.

- [X] T026 [P] [US1] Vérification OpenRouter dans `crates/tc-providers/src/openrouter/{mod.rs,verify.rs}` : `GET /key` (contracts/provider-adapter.md §3) ; fixtures `key_ok.json`, `key_401.json` dans `crates/tc-providers/tests/fixtures/openrouter/` ; tests wiremock `crates/tc-providers/tests/openrouter_verify.rs`
- [X] T027 [P] [US1] Vérification + liste des voix ElevenLabs dans `crates/tc-providers/src/elevenlabs/{mod.rs,verify.rs,voices.rs,error.rs}` : `GET /v1/user/subscription`, `GET /v2/voices` paginé, désérialisation de `detail` objet/tableau et classification des erreurs (contracts/provider-adapter.md §4) ; fixtures `subscription_ok.json`, `subscription_401.json`, `voices_page1.json`, `voices_page2.json` ; tests `crates/tc-providers/tests/elevenlabs_verify.rs`
- [X] T028 [P] [US1] Vérification fal dans `crates/tc-providers/src/fal/{mod.rs,verify.rs,error.rs}` : `GET /v1/models/pricing?endpoint_id=` + classification des erreurs fal (contracts/provider-adapter.md §5) ; fixtures `pricing_ok.json`, `pricing_401.json`, `error_403_locked.json` ; tests `crates/tc-providers/tests/fal_verify.rs`
- [X] T029 [US1] Service fournisseurs dans `crates/tc-engine/src/providers.rs` : `set_key`, `verify` (met à jour `AppSettings.providers[*].lastStatus`/`lastVerifiedAt`), `delete_key`, `list_providers`, `catalog_for(capability)` (seulement les fournisseurs connectés, hors `deprecated`), modèles par défaut par capacité ; tests d'intégration `crates/tc-engine/tests/providers_settings.rs` (MemoryStore + wiremock), y compris `secrets_audit` du workspace (SC-006)
- [X] T030 [US1] Commandes Tauri dans `app/src-tauri/src/commands/settings.rs` : `settings_get`, `settings_update`, `providers_list`, `provider_set_key`, `provider_verify`, `provider_delete_key`, `catalog_list`, `catalog_warnings`, `doctor` (contracts/tauri-commands.md « Réglages et services ») ; régénérer `app/src/bindings.ts`
- [X] T031 [US1] Écran Réglages dans `app/src/features/settings/{SettingsPage.tsx,ProvidersSection.tsx,ProviderCard.tsx,ModelsSection.tsx,GeneralSection.tsx}` : carte par service (champ clé masqué, Vérifier, Supprimer, état, message d'erreur traduit), modèle par défaut par étape avec prix indicatif, budget par défaut, langue, chemin ffmpeg + état `doctor` ; textes FR/EN ; tests Vitest `app/tests/settings.test.tsx`

**Checkpoint**: US1 utilisable seule.

---

## Phase 4: User Story 2 — Série, personnages, décors, habillage (Priority: P1)

**Goal**: créer « Mr Lonely Comedy » avec bible, personnages importés + voix, décors, habillage (logo, générique, carton de fin).

**Independent Test**: quickstart.md §3 ligne US2.

- [X] T032 [P] [US2] TTS horodaté ElevenLabs dans `crates/tc-providers/src/elevenlabs/{tts.rs,alignment.rs}` : `submit` capacité `Voice` (contracts/provider-adapter.md §4), décodage `audio_base64`, regroupement des caractères en `WordTiming` (retrait des balises `[…]`, repli uniforme si `alignment` nul), coût via en-tête `character-cost` sinon catalogue ; fixtures `tts_with_timestamps_ok.json`, `tts_402.json`, `tts_401_quota.json`, `tts_422.json`, `tts_429.json` ; tests `crates/tc-providers/tests/elevenlabs_tts.rs`
- [X] T033 [US2] Service séries dans `crates/tc-engine/src/series.rs` : créer/lister/lire/modifier une série (data-model.md `Series.name`, `Series.language`, `Series.style`, `Series.bible`), CRUD personnages + import d'images (`Character.referenceImages`), CRUD décors (`SetLocation.*`), habillage (`Branding.logo`, `Branding.intro`, `Branding.endCard`, `Branding.audioFiles`, validation `AudioClip` contre la durée réelle via `probe`), suppression de personnage refusée s'il est utilisé (`Conflict`), écoute de voix = job `Voice` sans plan (coût affiché avant, ledger) ; tests `crates/tc-engine/tests/series.rs` (import de vraies images JPEG et d'une chanson MP3 copiées en tempdir ; depuis le 2026-11-26, médias générés par `tc-testkit` au lieu des fichiers personnels de `assets/`)
- [X] T034 [US2] Commandes Tauri dans `app/src-tauri/src/commands/series.rs` : `series_*`, `character_*`, `set_*`, `branding_*`, `voices_list`, `voice_preview`, `estimate_voice_preview` (contracts/tauri-commands.md « Séries… ») ; régénérer les liaisons
- [X] T035 [US2] Écrans séries dans `app/src/features/series/{SeriesListPage.tsx,SeriesPage.tsx,StyleBibleTab.tsx,CharactersTab.tsx,CharacterEditor.tsx,VoicePicker.tsx,SetsTab.tsx,BrandingTab.tsx,AudioClipPicker.tsx}` : liste + création, onglets Style & bible / Personnages (glisser-déposer d'images, rappel « un seul perso, sans texte »), sélecteur de voix (recherche, écoute avec coût), Décors, Habillage (logo : position/opacité ; générique : image + extrait audio avec points d'entrée/sortie et bouton d'écoute, position « après l'accroche »/« au début » ; carton de fin) ; tests Vitest `app/tests/series.test.tsx`
- [X] T036 [US2] Création et clonage de voix ElevenLabs dans `crates/tc-providers/src/elevenlabs/{design.rs,clone.rs}` : traits `VoiceDesigner`/`VoiceCloner` (contracts/provider-adapter.md §4) ; **lire d'abord la doc officielle** (research.md §R7) et écrire les fixtures conformes (`design_previews_ok.json`, `design_save_ok.json`, `clone_ok.json`, `plan_insufficient.json`) ; tests `crates/tc-providers/tests/elevenlabs_voice_design.rs`
- [X] T037 [US2] Services et commandes voix + musique de série : `crates/tc-engine/src/voices.rs` (`voice_design_previews` en job payant avec estimation, `voice_design_save`, `voice_clone` avec consentement obligatoire — data-model.md `VoiceOrigin`, `CloneConsent` — échantillons copiés), `crates/tc-engine/src/series_music.rs` (data-model.md `Series.backgroundMusic` : import avec droits confirmés, génération instrumentale en job, retrait, ≤ 5), commandes Tauri `voice_design_*`, `voice_clone`, `series_music_*` dans `app/src-tauri/src/commands/voices.rs` ; tests `crates/tc-engine/tests/voices_music.rs`
- [X] T038 [US2] Interface : `app/src/features/series/{VoiceDesignDialog.tsx,VoiceCloneDialog.tsx,SeriesMusicTab.tsx}` (description → échantillons à écouter → garder ; clonage avec case de consentement et nom de la personne ; musiques de série : importer avec case « j'ai les droits », générer, écouter, retirer) ; tests Vitest `app/tests/voices_music.test.tsx`

**Checkpoint**: US2 utilisable seule.

---

## Phase 5: User Story 3 — De l'idée au script validé (Priority: P1)

**Goal**: générer un script structuré conforme à la bible, l'éditer, voir le coût de l'épisode, valider (pause 1).

**Independent Test**: quickstart.md §3 ligne US3.

- [X] T039 [P] [US3] Génération OpenRouter dans `crates/tc-providers/src/openrouter/{chat.rs,error.rs}` : `submit` capacité `Text` en sortie JSON stricte (contracts/provider-adapter.md §3 : `require_parameters`, erreurs en HTTP 200, `finish_reason`), `usage.cost` → `reported_cost` ; fixtures `chat_script_ok.json` (script valide pour la série de test), `chat_200_error.json`, `chat_length_empty.json`, `chat_402.json`, `chat_403_moderation.json`, `chat_429.json` ; tests `crates/tc-providers/tests/openrouter_chat.rs`
- [X] T040 [P] [US3] Prompts du script dans `crates/tc-engine/src/prompts/{mod.rs,script.rs}` : prompt système dans la langue de la série (bible, personnages avec descriptions et ids, décors, ton, durée cible, résumés des 10 derniers épisodes avec consigne d'épisode autonome sans répéter leurs chutes — FR-010a, règles : une réplique par plan, plan ≤ 10 s, accroche dans le 1er plan, pas d'emoji dans les répliques), instanciation de `contracts/script.schema.json` avec les enums `{{CAST_IDS}}`/`{{SET_IDS}}` ; tests instantanés (insta) `crates/tc-engine/tests/prompts_script.rs`
- [X] T041 [US3] Pipeline script dans `crates/tc-engine/src/pipeline/script.rs` : `episode_create` (data-model.md `Episode.*` ; attribue la musique de série la moins récemment utilisée ; **lance automatiquement** `script_generate` — FR-014), `script_generate` (job `Text` ; remplit `Episode.summary`), conversion `ScriptOutput` → `Script` (validation des ids, `Line.text` 1–400, hashtags `^#[\p{L}\p{N}_]+$` ≤ 10, `Shot.plannedDurationS` ≈ 15 car./s + 0,6 s, avertissements `LineTooLong`), `script_update` (`StageLocked` hors `ScriptDraft`), `script_validate` (**lance automatiquement** le storyboard une fois T047 disponible : point d'extension `on_script_validated`), `script_unlock` (marquage `stale`), `episode_estimate` (toutes capacités, via `tc-catalog::estimate`) ; tests `crates/tc-engine/tests/pipeline_script.rs` (wiremock OpenRouter)
- [X] T042 [US3] Commandes Tauri dans `app/src-tauri/src/commands/episode.rs` : `episode_list`, `episode_create`, `episode_get`, `episode_estimate`, `script_generate`, `script_update`, `script_validate`, `script_unlock` ; régénérer les liaisons
- [X] T043 [US3] Écrans épisode dans `app/src/features/episode/{EpisodePage.tsx,StageStepper.tsx,IdeaForm.tsx,ScriptEditor.tsx,ShotCard.tsx,PublicationEditor.tsx,EstimatePanel.tsx}` : fil d'étapes (Idée → Script → Storyboard → Vidéo → Montage → Export) + jauge de budget, formulaire d'idée (cast, ton, durée), éditeur de script (cartes de plans, réordonnancement par glisser-déposer avec dnd-kit, ajout/suppression, locuteur, hors champ, décor, avertissements), résumé d'une phrase, légende + hashtags, estimation par étape, bouton « Valider le script » ; tests Vitest `app/tests/script.test.tsx`

**Checkpoint**: US3 utilisable seule.

---

## Phase 6: User Story 4 — Voix et storyboard, deuxième validation (Priority: P1)

**Goal**: voix de chaque réplique (durées exactes) + image clé par plan avec références ; régénérer, choisir une prise ; valider en confirmant le coût vidéo (pause 2).

**Independent Test**: quickstart.md §3 ligne US4.

- [X] T044 [P] [US4] File d'attente fal dans `crates/tc-providers/src/fal/{queue.rs,upload.rs}` : téléversement (initiate + PUT sans auth, `UploadCache`), `submit` (URLs renvoyées conservées telles quelles), `poll` (202/200, `COMPLETED` + `error` → `Failed`), lecture immédiate du résultat, `cancel`, classification des erreurs (contracts/provider-adapter.md §5) ; fixtures `upload_initiate_ok.json`, `submit_ok.json`, `status_in_queue.json`, `status_in_progress.json`, `status_completed.json`, `status_completed_error.json`, `error_422_content_policy.json`, `error_401.json`, `cancel_ok.json` ; tests `crates/tc-providers/tests/fal_queue.rs`
- [X] T045 [US4] Capacité `Image` fal dans `crates/tc-providers/src/fal/image.rs` : corps via `paramMap` (références téléversées, `aspect_ratio` 9:16), extraction `outputPath` ; fixture `result_image_ok.json` ; tests `crates/tc-providers/tests/fal_image.rs`
- [X] T046 [P] [US4] Prompt d'image clé dans `crates/tc-engine/src/prompts/keyframe.rs` : style de la série + description du plan + cadrage + noms et descriptions des personnages présents + décor + « image verticale 9:16, même style que les références » ; choix des références (images des personnages présents puis du décor puis du style, tronqué à `limits.maxRefImages`) ; tests instantanés `crates/tc-engine/tests/prompts_keyframe.rs`
- [X] T047 [US4] Pipeline storyboard dans `crates/tc-engine/src/pipeline/storyboard.rs` : `storyboard_generate` (jobs `Voice` par plan à réplique — voix obligatoire du personnage, sinon erreur explicite —, recalcul de la durée finale de chaque plan selon data-model.md `Shot.plannedDurationS` : `leadIn 0,25 + voix + tail 0,35`, arrondi au pas du modèle vidéo, plafonné par data-model.md « LineTooLong », puis jobs `Image`), `element_regenerate` (nouvelle `Take`, `promptOverride`/`modelOverride`, estimation renvoyée), `take_select`, `take_import` (data-model.md `Take.origin` `Imported` pour `Keyframe`/`Video` : copie, probe, coût 0, active ; un clip importé dispense le plan du job `Video`), branchement `on_script_validated` → `storyboard_generate`, `storyboard_validate` (prises actives requises, `confirmCostUsdMicros` ≥ estimation vidéo + lip-sync des plans sans clip importé ; **lance automatiquement** l'étape vidéo une fois T051 disponible : point d'extension `on_storyboard_validated`) ; tests `crates/tc-engine/tests/pipeline_storyboard.rs` (wiremock ElevenLabs + fal ; seule la prise régénérée est facturée — SC-007)
- [X] T048 [US4] Commandes Tauri dans `app/src-tauri/src/commands/{pipeline.rs,jobs.rs}` : `storyboard_generate`, `storyboard_validate`, `element_regenerate`, `take_select`, `take_import`, `budget_raise`, `jobs_list`, `job_cancel`, `job_resolve_ambiguous` ; régénérer les liaisons
- [X] T049 [US4] Écran storyboard dans `app/src/features/episode/{StoryboardView.tsx,StoryboardShotCard.tsx,RegenerateDialog.tsx,TakeCarousel.tsx,ConfirmCostDialog.tsx}` + `app/src/components/{AudioPlayer.tsx,JobStatus.tsx}` : grille des plans (image clé, lecteur de voix, réplique, état du job, coût), régénération (consigne/modèle + coût estimé), import de sa propre image clé ou de son propre clip par plan (gratuit), carrousel de prises, validation avec confirmation du coût vidéo ; tiroir des travaux : états, annulation, résolution des jobs `needs_attention` (avertissement « peut être facturé deux fois ») ; tests Vitest `app/tests/storyboard.test.tsx`

**Checkpoint**: US4 utilisable seule.

---

## Phase 7: User Story 5 — Plans animés et lèvres synchronisées (Priority: P1)

**Goal**: animer chaque image clé (vidéo muette), synchroniser les lèvres, robustesse aux fermetures, respect du plafond.

**Independent Test**: quickstart.md §3 lignes US5 et US5 Budget.

- [X] T050 [P] [US5] Capacités `Video` et `LipSync` fal dans `crates/tc-providers/src/fal/{video.rs,lipsync.rs}` : durée typée selon `paramMap` (`:int`/`:string`, bornée par `limits`), résolution, `stripAudio` reporté dans `GenOutput`, lip-sync (`video_url`, `audio_url` téléversés) ; fixtures `result_video_ok.json`, `result_lipsync_ok.json` ; tests `crates/tc-providers/tests/fal_video.rs`
- [X] T051 [US5] Pipeline vidéo dans `crates/tc-engine/src/pipeline/video.rs` : branchement `on_storyboard_validated` → `video_generate` (FR-014) ; `video_generate` (job `Video` par plan sans prise active ni clip importé, durée = durée finale du plan), puis job `LipSync` pour chaque plan à réplique à l'écran (`Line.offScreen = false`) dès que sa vidéo est prête, passage automatique à `Assembly` (data-model.md §5), événement `budget://blocked` quand le plafond bloque, plans déjà lancés terminés ; tests `crates/tc-engine/tests/pipeline_video.rs` : bout en bout wiremock, plafond 0,50 $ → aucun job vidéo, **reprise après redémarrage pendant le polling sans nouvel appel `submit`** (compteurs wiremock), crédit épuisé à mi-parcours (plans réussis conservés)
- [X] T052 [US5] Commande Tauri `video_generate` dans `app/src-tauri/src/commands/pipeline.rs` ; régénérer les liaisons
- [X] T053 [US5] Écran vidéo dans `app/src/features/episode/{VideoView.tsx,VideoShotCard.tsx,CompareTakesDialog.tsx,BudgetBlockedDialog.tsx}` : grille des plans avec état et progression en direct, coût engagé cumulé, comparaison de prises côte à côte (lecteurs vidéo via le protocole d'assets), régénération d'un plan, dialogue « plafond atteint » (relever ou annuler) ; tests Vitest `app/tests/video.test.tsx`

**Checkpoint**: US5 utilisable seule.

---

## Phase 8: User Story 6 — Montage, sous-titres, musique, export (Priority: P1)

**Goal**: assembler l'épisode (voix, musique avec ducking, bruitages, sous-titres mot à mot, habillage), aperçu, export 1080×1920 + `publication.txt`, sans aucun appel payant.

**Independent Test**: quickstart.md §3 ligne US6.

- [X] T054 [P] [US6] Timeline dans `crates/tc-render/src/timeline.rs` : fonction pure `build_timeline(&Series, &Episode) -> Timeline` : segments vidéo (prise finale active = lip-sync sinon vidéo, `Shot.trim`), segment générique (`Branding.intro`, après le 1er plan par défaut), carton de fin (`Branding.endCard`), événements audio (voix à `début du plan + 0,25 s`, bruitages `SfxCue.atS`, extraits `AudioClip` d'habillage, musique coupée pendant les segments d'habillage), découpage des sous-titres en groupes de `SubtitleSettings.maxWordsPerChunk` mots depuis `WordTiming` (repli uniforme), surcharges de texte ; tests unitaires (durée totale = somme des segments)
- [X] T055 [P] [US6] Sous-titres ASS dans `crates/tc-render/src/subtitles.rs` : préréglage `TikTokBold` (police grasse, contour noir épais, mot courant surligné en jaune), marges de la zone sûre de research.md §R5, échappement ASS ; tests instantanés `crates/tc-render/tests/subtitles.rs`
- [X] T056 [US6] Rendu ffmpeg dans `crates/tc-render/src/{ffmpeg.rs,render.rs,progress.rs}` : recettes de research.md §R5 — normalisation de chaque segment (1080×1920, 30 i/s, yuv420p, audio retiré, prolongation `tpad` si trop court, découpe si trop long), concaténation, mixage (voix + musique avec `sidechaincompress` + bruitages `adelay`/`amix normalize=0` + habillage), `loudnorm` −14 LUFS, incrustation des sous-titres ASS et du logo, encodage H.264 + AAC `+faststart` ; profil aperçu 540×960 `ultrafast` ; progression via `-progress pipe:1` ; annulation ; cache des segments normalisés dans `render/` ; tests réels `crates/tc-render/tests/render.rs` sur médias factices (T005) : ffprobe → 1080×1920, H.264 + AAC, durée ± 0,1 s (SC-008)
- [X] T057 [P] [US6] Fichier de publication et couverture dans `crates/tc-render/src/{publication.rs,cover.rs}` : `publication.txt` (légende, hashtags, rappel « activer l'étiquette contenu généré par IA sur TikTok » en FR/EN selon la langue de la série) ; `cover.png` 1080×1920 (FR-034a, data-model.md `EditDecisions.cover` : image clé du plan choisi, recadrée 9:16, titre en gros avec la police cartoon via un fichier ASS rendu sur une image, dans la zone sûre de research.md §R5, aucun filtre GPL-only) dans `exports/<horodatage>/` ; tests (dimensions, présence des fichiers)
- [X] T058 [P] [US6] Musique et bruitages : ElevenLabs `crates/tc-providers/src/elevenlabs/{music.rs,sfx.rs}` (réponses binaires) et fal `crates/tc-providers/src/fal/audio.rs` (`outputPath` `audio.url`) ; fixtures `sfx_ok.mp3`, `music_ok.mp3` (générées par testkit), `result_audio_ok.json` ; tests `crates/tc-providers/tests/audio.rs`
- [X] T059 [US6] Service montage dans `crates/tc-engine/src/edit.rs` : `timeline_get`, `edit_update` (data-model.md `EditDecisions.*`, `Shot.trim`, `SubtitleSettings.overrides`), `media_import` (`rightsConfirmed` obligatoire), `music_generate`, `sfx_generate` (jobs payants avec estimation), `preview_render`/`export_render` (aucun job payant — FR-035 ; l'export produit vidéo + couverture + publication), `cover_preview`, annulation de rendu, passage à `Exported` ; tests `crates/tc-engine/tests/edit_export.rs`
- [X] T060 [US6] Commandes Tauri dans `app/src-tauri/src/commands/edit.rs` : `timeline_get`, `edit_update`, `media_import`, `music_generate`, `sfx_generate`, `preview_render`, `export_render`, `cover_preview`, `render_cancel` + événements `render://progress|done|failed` ; régénérer les liaisons
- [X] T061 [US6] Écran montage dans `app/src/features/episode/{EditView.tsx,Timeline.tsx,TimelineTrack.tsx,PreviewPlayer.tsx,Inspector.tsx,MusicPanel.tsx,ExportPanel.tsx}` : timeline (pistes vidéo avec vignettes, voix, musique, bruitages, sous-titres, segments d'habillage ; zoom ; tête de lecture), aperçu (rendu puis lecture via le serveur média local), inspecteur (découpe, prise, texte de sous-titre, volumes, habillage activé/désactivé), musique (choisir/importer avec case « j'ai les droits »/générer avec coût), couverture (aperçu, choix du plan, titre modifiable), export (progression, ouvrir le dossier, copier la légende, rappel étiquette IA) ; tests Vitest `app/tests/edit.test.tsx`
- [X] T062 [US6] CLI `toon` dans `crates/tc-cli/src/{main.rs,commands/*.rs}` : `doctor`, `catalog check|list`, `estimate`, `render`, `ledger`, `run --until` (contracts/cli.md : codes de sortie, `--json`, variables `TOON_*_BASE_URL`) ; tests `crates/tc-cli/tests/cli.rs` (assert_cmd)

**Checkpoint**: MVP complet (US1–US6) : de l'idée au MP4.

---

## Phase 9: User Story 7 — Suivre ses dépenses (Priority: P2)

- [X] T063 [US7] Résumé des dépenses dans `crates/tc-engine/src/ledger.rs` : `ledger_episode` (total, par capacité, par fournisseur, lignes, écart estimé/réel) + commande Tauri `app/src-tauri/src/commands/ledger.rs` ; tests `crates/tc-engine/tests/ledger.rs`
- [X] T064 [US7] Écran Dépenses dans `app/src/features/spending/{SpendingPage.tsx,EpisodeSpending.tsx}` (tableau par étape/fournisseur, écart estimé/réel, plafond par défaut modifiable) ; tests Vitest `app/tests/spending.test.tsx`

---

## Phase 10: User Story 8 — Ajouter un modèle sans toucher au reste (Priority: P2)

- [X] T065 [US8] Surcharge de catalogue : chargement de `<workspace>/catalog.override.json` au démarrage et à la demande, avertissements visibles dans Réglages (`catalog_warnings`) ; test d'intégration `crates/tc-engine/tests/catalog_override.rs` : modèle fictif ajouté → listé avec son prix → génération réussie contre wiremock ; entrée invalide → avertissement, reste fonctionnel (SC-009)

---

## Phase 11: User Story 9 — Interface FR/EN (Priority: P3)

- [X] T066 [US9] Traductions anglaises complètes dans `app/src/i18n/en.json`, bascule de langue sans redémarrage dans Réglages, test `app/tests/i18n-coverage.test.ts` (toute clé FR existe en EN et inversement ; aucune chaîne en dur détectée dans `app/src/features/**` par une règle de lint)

---

## Phase 12: Polish & transverse

- [X] T067 Test de bout en bout `crates/tc-cli/tests/e2e_pipeline.rs` : série de test → `run --until script|storyboard|video --yes` contre les trois faux serveurs → `render` → ffprobe du MP4 → `secrets_audit` du workspace, des journaux et des exports (SC-005, SC-006, SC-007, SC-008)
- [X] T068 [P] Journalisation `tracing` (fichier tournant dans `<workspace>/logs/`, masquage des secrets vérifié par test), `cargo deny check licenses` propre, `README.md` racine (installation, `pnpm -C app tauri dev`, structure, sécurité des clés)
- [X] T069 Validation finale selon `specs/001-ai-cartoon-studio/quickstart.md` §1–§4 ; rapport `specs/001-ai-cartoon-studio/implementation-report.md` (tâches faites, tests, écarts, points à vérifier avec de vraies clés)

---

## Dependencies & Execution Order

- **Setup (T001–T005)** → **Foundational (T006–T025)** → récits.
- Dans Foundational : T006 → (T007, T009) → T008 ; T010 → T011 ; T012, T013 indépendants ;
  T014 après T010+T013 ; T015 → T016 ; T017 après T015 ; T018 après T005 ; T019 après T014+T016 ;
  T020 après T011+T012+T014+T016+T017 ; T021, T022 après T020 ; T023 après T021+T022 ;
  T024 après T020 ; T025 après T003+T004+T024.
- **US1 (T026–T031)** dépend des fondations. **US2** dépend de US1 (clés) pour l'écoute des voix
  (sinon indépendante). **US3** dépend de US2 (série + cast). **US4** dépend de US3. **US5** de
  US4. **US6** : T054–T058 ne dépendent que des fondations (rendu sur médias factices) ; T059–T061
  dépendent de US5 pour le flux complet. **US7, US8** après fondations (+ jobs). **US9** à la fin.
- Liaisons TS : toute tâche qui ajoute une commande Tauri régénère `app/src/bindings.ts` ; les
  tâches d'écran passent après leur tâche de commandes.

## Parallel Example (au plus 3 agents simultanés)

```text
Vague A : T006, T010, T012          (domaine / catalogue / secrets)
Vague B : T007, T009, T013          (séries / réglages / HTTP)
Vague C : T008, T015, T018          (épisode / workspace / probe)
US1     : T026, T027, T028          (trois adaptateurs en parallèle)
US6     : T054, T055, T057          (timeline / ASS / publication) pendant que US4–US5 avancent
```

## Implementation Strategy

1. **MVP** = Setup + Foundational + US1 → US6 : de l'idée au MP4, utilisable pour la chaîne.
2. Puis US7 (dépenses), US8 (catalogue extensible), US9 (anglais), Polish.
3. Chaque checkpoint : tous les tests verts, commit, application lançable (`pnpm -C app tauri dev`).
4. Les essais réels (payants) se font avec le porteur du projet (quickstart.md §5), jamais pendant
   l'exécution automatique.

## Phase 13: Convergence

- [X] T070 Renommer le média d'`Intro` et d'`EndCard` en `media: AssetPath` dans `crates/tc-domain/src/series.rs` (alias serde `image` : les anciens `series.json` se chargent toujours et sont réécrits avec `media`), ajouter une fonction qui distingue une vidéo (extension `mp4`/`mov`/`webm`) d'une image, mettre à jour la documentation ; tests d'abord (lecture de l'ancienne clé, aller-retour qui écrit `media`, détection vidéo) selon FR-008c, data-model Branding (missing)
- [X] T071 Accepter une image ou une vidéo pour `BrandingSlot::Intro` / `EndCard` dans `crates/tc-engine/src/series/branding.rs` (`branding_import` : PNG/JPEG/WebP ou MP4/MOV/WebM avec une piste vidéo lisible via `probe`, limite de taille vidéo, remplacer le média garde les réglages ; une vidéo importée dans un emplacement sans extrait audio fixe `durationS` à la durée de la vidéo ; `branding_update` qui retire l'extrait revient à la durée de la vidéo, sinon 3 s / 2 s) ; tests dans `crates/tc-engine/tests/series.rs` avec des clips générés par ffmpeg selon FR-008c, Clarifications 2026-11-26 (missing)
- [X] T072 Rendre un générique / carton de fin vidéo dans `crates/tc-render/src/{timeline.rs,ffmpeg.rs,render.rs}` : les segments portent le média et sa nature ; une vidéo est ajustée dans 1080×1920 sur une copie floutée d'elle-même (`gblur` LGPL, même rendu qu'une image), son propre son est retiré, une vidéo plus courte garde sa dernière image et une plus longue est coupée à la durée du segment ; images inchangées ; tests unitaires des arguments + vrai rendu dans `crates/tc-render/tests/render.rs` (sortie 1080×1920 à 30 i/s, durée exacte, uniquement l'audio d'habillage) selon FR-008c (missing)
- [X] T073 Mettre à jour la couche Tauri dans `app/src-tauri/src/commands/series.rs` (documentation des emplacements, import d'une vidéo en générique / carton de fin, tests) et régénérer les liaisons TypeScript (champ `media`) selon contracts/tauri-commands `branding_import` (missing)
- [X] T074 Permettre au générique et au carton de fin de prendre une image ou une vidéo dans `app/src/features/series/BrandingTab.tsx` (sélecteur images + vidéos de `files.ts`, zone de dépôt, aperçu `<video muted loop playsInline>` via le serveur média pour une vidéo, durée affichée, textes FR/EN dans `app/src/i18n/`), tests Vitest dans `app/tests/series.test.tsx` selon FR-008c, US2 (missing)
- [X] T075 Aligner fixtures et docs : `crates/tc-domain/tests/fixtures/series_full.json` garde une ancienne clé `image` (couverte par un test) et une nouvelle fixture utilise `media` ; `crates/tc-testkit/src/builders.rs` construit avec `media` ; README « Habillage » et quickstart US2 disent « image ou vidéo » selon FR-008c, quickstart US2 (partial)

## Phase 14: Convergence

- [X] T076 Ajouter la licence de sortie au catalogue : champ facultatif `license { name, commercialUse }` dans `crates/tc-catalog/src/model.rs` et `specs/001-ai-cartoon-studio/contracts/catalog.schema.json`, puis les modèles `voix/voxtral` (CC BY-NC 4.0, `commercialUse: false`) et `voix/ming` (MIT) de capacité `Voice` à 0 $ (`PerThousandChars` 0) dans `catalog/models.json` ; tests d'abord (lecture, validation, absence = usage commercial selon le service) selon FR-041, data-model ModelSpec (missing)
- [X] T077 Lier une voix à son modèle : champ `model: Option<String>` de `VoiceAssignment` dans `crates/tc-domain/src/series.rs` (anciens fichiers sans le champ lus tels quels) et choix du modèle de voix dans `crates/tc-engine/src/pipeline/storyboard.rs` (`voice_model`) et `crates/tc-engine/src/series/voices.rs` : un modèle lié l'emporte, un modèle demandé qui ne correspond pas est refusé (`errors.voiceModelMismatch`) ; tests d'abord selon FR-040, data-model VoiceAssignment (missing)
- [X] T078 Écrire l'adaptateur du service local dans `crates/tc-providers/src/voix/` (capacité `Voice` + `VoiceLibrary` + écoute d'une voix décrite Ming) selon contracts/provider-adapter.md §5bis : aucun en-tête d'autorisation, `GET /etat`, `GET /voix` → `voxtral:<voix>` / `ming:style:<style>`, `POST /synthese` sans `sortie` (audio wav + `X-Duree`, `word_timings: None`, coût 0), moteur déduit du `voiceId` et contrôlé contre le modèle, délai 180 s, erreurs `{"erreur"}` → `InvalidRequest`/`Transient`/`Unreachable` ; fixtures et tests wiremock dans `crates/tc-testkit` selon FR-040 (missing)
- [X] T079 Rendre un service sans clé utilisable dans `crates/tc-engine/src/providers.rs` et les réglages (`ProviderSettings.baseUrl`, défaut `http://127.0.0.1:8767` pour `voix`) : vérification par `GET /etat` (Connected / Unreachable avec l'indication `voix api on`), aucune lecture du trousseau pour ce service, modèles proposés quand le service répond, enregistrement de l'adaptateur dans le shell (`app/src-tauri/src/state.rs` ou équivalent) ; tests d'intégration selon FR-040, data-model AppSettings (missing)
- [X] T080 Limiter le service `voix` à une synthèse à la fois dans `crates/tc-engine/src/jobs/` (limite par service, `voix` = 1, les autres gardent `maxConcurrentJobsPerProvider`) ; test de la file selon contracts/provider-adapter.md §5bis (missing)
- [ ] T081 Demander une confirmation avant l'export d'un épisode dont une prise de voix active vient d'un modèle à usage non commercial : information exposée par le moteur (liste des modèles concernés) et dialogue FR/EN dans `app/src/features/episode/ExportPanel.tsx` (export refusé sans confirmation, aucun appel payant) ; tests moteur + Vitest selon FR-041 (missing)
- [ ] T082 Interface du service local : carte « Voix locale » dans `app/src/features/settings/` (adresse réglable, « Vérifier », message `voix api on`), voix `voix` dans la bibliothèque des personnages avec badge « non commercial » pour Voxtral, voix décrite Ming (écoute gratuite) dans l'écran de création de voix, badge dans le choix du modèle de voix ; textes FR/EN, tests Vitest selon FR-040, FR-041 (missing)
- [X] T083 Documenter le service local : `README.md` (prérequis `voix api on`, licences Voxtral/Ming), `specs/001-ai-cartoon-studio/quickstart.md` (scénario voix locale) et `specs/001-ai-cartoon-studio/contracts/tauri-commands.md` (réglage de l'adresse du service) selon FR-040 (partial)
