# Implementation Plan: Studio de dessins animés IA pour TikTok

**Branch**: `001-ai-cartoon-studio` | **Date**: 2026-11-25 | **Spec**: [spec.md](./spec.md)

**Input**: Feature specification from `/specs/001-ai-cartoon-studio/spec.md`

## Summary

Application de bureau (Tauri 2) dont le cœur Rust orchestre un pipeline de génération de dessins
animés verticaux : script (LLM via OpenRouter, sortie JSON stricte) → voix (ElevenLabs, avec
horodatage par caractère) → images clés (fal.ai, édition d'image multi-références pour la
cohérence des personnages et décors) → **pause de validation** → vidéo image-to-video (fal.ai,
sans son) → lip-sync (fal.ai) → montage et export ffmpeg 1080×1920 (sous-titres ASS mot à mot,
musique avec ducking, habillage). Chaque capacité est une interface Rust ; chaque fournisseur est
un adaptateur ; le catalogue des modèles et des tarifs est une donnée JSON. Les générations passent
par une file de travaux persistée en SQLite, avec garde de budget, cache par empreinte BLAKE3 et
registre des dépenses. Les clés restent dans le trousseau du système.

## Technical Context

**Language/Version**: Rust stable 1.93 (édition 2024) ; TypeScript 5.x strict ; Node 22 ; pnpm

**Primary Dependencies**: versions exactes dans [research.md](./research.md) §R1 — tauri 2.12 +
tauri-specta `=2.0.0-rc.29` (liaisons TS), tokio, reqwest 0.13 (rustls), serde, rusqlite 0.43
(bundled), keyring 4.2, secrecy, blake3, uuid v7, thiserror, tracing, schemars 1.2, async-trait,
axum 0.8 + tower-http 0.7 (serveur média local), wiremock (tests), tempfile, insta, clap ;
frontend React 19 + Vite 8 + TypeScript ~6.0 + Tailwind 4 + shadcn/ui, TanStack Query,
react-router 7, dnd-kit, i18next, Vitest, Biome.

**Storage**: dossiers de projet JSON lisibles (cf. [contracts/project-format.md](./contracts/project-format.md))
+ SQLite `toon.db` (jobs, ledger, cache) + trousseau du système pour les clés.

**Testing**: `cargo test` (unitaires + intégration), wiremock pour tous les fournisseurs,
ffmpeg réel pour le rendu (médias factices générés par `lavfi`), Vitest + Testing Library pour
l'interface, test de bout en bout CLI contre faux serveurs, audit de secrets.

**Target Platform**: Linux x86_64 (Mint 22 / Ubuntu 24.04) en v1 ; code compatible Windows 10+
et macOS 13+ (pas d'installeur en v1).

**Project Type**: desktop-app (cœur Rust en bibliothèques + CLI + shell Tauri + interface web).

**Performance Goals**: interface fluide (60 fps, aucune commande bloquante > 100 ms sur le thread
principal) ; export d'un épisode de 90 s en < 3 min (SC-010) ; aperçu 540×960 en < 45 s.

**Constraints**: zéro appel payant dans les tests ; aucun secret sur disque hors trousseau ;
licences compatibles distribution commerciale fermée ; ffmpeg en processus externe uniquement ;
fonctionne hors ligne pour montage/export.

**Scale/Scope**: 1 utilisateur ; ~10 séries, ~20 personnages/série, ~200 épisodes ; ~40 plans
par épisode max ; ~15 écrans.

## Constitution Check

*GATE: Must pass before Phase 0 research. Re-check after Phase 1 design.*

| Principe | Comment le plan le respecte | État |
|----------|-----------------------------|------|
| I. Fournisseurs interchangeables | Trait `ProviderAdapter` + types de requête par capacité dans `tc-providers` ; le moteur ne connaît que les traits ; catalogue JSON (`catalog/models.json`) validé par schéma ; un nouveau modèle = une entrée de catalogue ; un nouveau service = un module adaptateur enregistré dans le registre | ✅ |
| II. BYOK et secrets | `tc-secrets` : trait `SecretStore` (trousseau OS / mémoire pour tests) ; `secrecy::SecretString` partout ; `Debug` masqué ; journalisation sans en-têtes ; audit de secrets automatisé (SC-006) | ✅ |
| III. Argent sous contrôle | `CostEstimator` + `BudgetGuard` dans `tc-engine` (pas dans l'UI) ; cache par empreinte BLAKE3 ; ledger SQLite ; état `needs_attention` pour les appels ambigus | ✅ |
| IV. Tests d'abord, zéro appel payant | TDD par tâche ; wiremock + fixtures JSON pour chaque fournisseur ; tests réels `#[ignore]` + `TOON_LIVE_TESTS=1` ; tests de rendu sur vrais fichiers | ✅ |
| V. Cœur Rust, interface mince | 7 crates cœur testables sans GUI ; `app/src-tauri` = commandes fines ; CLI `toon` ; types TS générés | ✅ |
| VI. Travaux longs robustes | File de jobs SQLite, reprise au démarrage par polling (jamais de ré-envoi), backoff exponentiel, annulation, événements d'état | ✅ |
| VII. Simple et vendable | Un format (dialogues) ; i18n FR/EN dès la v1 ; chemins relatifs ; `directories` pour les dossiers OS ; licences vérifiées par `cargo deny` | ✅ |

Re-vérification après Phase 1 : ✅ aucun écart (voir Complexity Tracking : vide).

## Project Structure

### Documentation (this feature)

```text
specs/001-ai-cartoon-studio/
├── plan.md              # Ce fichier
├── research.md          # Phase 0 : décisions + faits vérifiés sur les API
├── data-model.md        # Phase 1 : entités, états, SQLite, budget
├── quickstart.md        # Phase 1 : scénarios de validation
├── contracts/
│   ├── provider-adapter.md     # trait Rust + mapping HTTP par fournisseur + erreurs
│   ├── catalog.schema.json     # schéma du catalogue de modèles
│   ├── catalog.example.json    # catalogue initial (modèles + tarifs)
│   ├── script.schema.json      # sortie structurée attendue du LLM
│   ├── project-format.md       # règles du format disque
│   ├── tauri-commands.md       # commandes IPC + événements
│   └── cli.md                  # commandes `toon`
└── tasks.md             # Phase 2 (/speckit-tasks)
```

### Source Code (repository root)

```text
Cargo.toml                    # workspace (resolver 3), [workspace.dependencies], lints
rust-toolchain.toml           # channel = "stable"
deny.toml                     # cargo-deny : licences autorisées (MIT, Apache-2.0, BSD-*, ISC, Zlib, MPL-2.0, Unicode-3.0, CC0-1.0)
catalog/
└── models.json               # catalogue initial embarqué (include_str!) — surchargeable dans le workspace
crates/
├── tc-domain/                # types purs : ids, UsdMicros, Series/Character/SetLocation/Branding,
│   └── src/                  #   Episode/Shot/Line/Take, EpisodeStage (machine à états), validations
├── tc-catalog/               # chargement + validation du catalogue, Pricing → estimation de coût
├── tc-secrets/               # trait SecretStore, KeyringStore, MemoryStore
├── tc-providers/             # trait ProviderAdapter, requêtes/sorties par capacité, HttpClient
│   ├── src/http.rs           #   (retries, masquage), ProviderError
│   ├── src/openrouter/       #   adaptateur texte
│   ├── src/fal/              #   adaptateur média (queue, upload, image, vidéo, lip-sync, musique, sfx)
│   ├── src/elevenlabs/       #   adaptateur voix (voix, TTS horodaté, sfx, musique)
│   ├── src/registry.rs       #   registre ProviderId → adaptateur
│   └── tests/fixtures/<provider>/*.json
├── tc-store/                 # workspace, settings.json, series/episode JSON (atomique, versions,
│   └── src/                  #   migrations), import de médias, SQLite (jobs, ledger, cache)
├── tc-engine/                # pipeline : étapes, prompts, CostEstimator, BudgetGuard, JobQueue +
│   └── src/                  #   workers, cache, invalidation (stale), événements
├── tc-render/                # ffprobe, timeline, sous-titres ASS, mixage audio, habillage,
│   └── src/                  #   aperçu/export via ffmpeg, publication.txt
├── tc-testkit/               # (dev) faux serveurs wiremock prêts à l'emploi, médias factices lavfi,
│   └── src/                  #   séries/épisodes d'exemple, audit de secrets
└── tc-cli/                   # binaire `toon` (cf. contracts/cli.md)
app/
├── package.json              # pnpm ; scripts dev/build/typecheck/lint/test
├── vite.config.ts
├── index.html
├── src/
│   ├── main.tsx, App.tsx, router.tsx
│   ├── bindings.ts           # GÉNÉRÉ par tauri-specta (ne pas éditer)
│   ├── lib/                  # ipc.ts (wrappers + TanStack Query), events.ts, money.ts, media.ts (URLs du serveur média)
│   ├── i18n/                 # index.ts, fr.json, en.json
│   ├── components/ui/        # shadcn/ui
│   ├── components/           # CostBadge, BudgetMeter, JobStatus, TakePicker, AudioPlayer, StageStepper…
│   └── features/
│       ├── settings/         # services & clés, modèles par étape, budget, langue, ffmpeg
│       ├── series/           # liste, série, bible, personnages, décors, habillage, voix
│       ├── episode/          # idée, script, storyboard, vidéo, montage (timeline), export
│       └── spending/         # registre des dépenses
├── tests/                    # Vitest + Testing Library
└── src-tauri/
    ├── Cargo.toml            # crate toon-creator-app
    ├── tauri.conf.json       # assetProtocol scope = workspace, CSP
    ├── capabilities/default.json
    ├── resources/fonts/      # Luckiest Guy (Apache-2.0) + Montserrat (OFL) + licences
    └── src/{main.rs, lib.rs, state.rs, commands/*.rs, events.rs, error.rs, media_server.rs}
```

**Structure Decision**: workspace Cargo multi-crates (une crate par responsabilité, pour des
tests isolés et un travail en parallèle par 3 agents sans conflits de fichiers) + application
Tauri dans `app/` (frontend Vite à la racine de `app/`, shell Rust dans `app/src-tauri`, membre du
workspace). Les dépendances entre crates sont acycliques :
`tc-domain ← tc-catalog ← tc-providers ← tc-engine ← {tc-cli, app}` ; `tc-secrets`, `tc-store`,
`tc-render` dépendent de `tc-domain` ; `tc-engine` dépend de tous ; `tc-testkit` uniquement en
`dev-dependencies`.

## Architecture du pipeline (résumé)

```text
           ┌────────── tc-engine ──────────────────────────────────────────────┐
UI/CLI ──▶ │ Pipeline (règles d'étapes) ─▶ CostEstimator ─▶ BudgetGuard ─▶ Cache │
           │        │                                             │ (hit → Take) │
           │        ▼                                             ▼ (miss)       │
           │  PromptBuilder (bible, style, persos, décor)    JobQueue (SQLite)     │
           │                                                  │ workers (≤3/fournisseur)
           └──────────────────────────────────────────────────┼───────────────────┘
                                                              ▼
                                    tc-providers : ProviderAdapter (submit / poll / cancel)
                                       openrouter │ fal (queue) │ elevenlabs
                                                              ▼
                                     téléchargement atomique ─▶ Take + ledger + cache
                                                              ▼
                                  tc-render : timeline → ffmpeg (aperçu / export)
```

Lecture des médias dans l'interface : serveur HTTP local (axum) sur `127.0.0.1:0` avec jeton,
requêtes `Range`, lecture seule limitée au workspace — `<video src="asset://">` ne fonctionne pas
sur WebKitGTK 2.52 (research.md §R8).

Ordre des générations d'un épisode (enchaînement automatique, FR-014) : `Text(script)` → pause 1 → `Voice` (tous les plans à
réplique) → durées des plans recalculées → `Image` (image clé par plan, références = images des
personnages présents + décor + style) → pause 2 (confirmation du coût vidéo) → `Video` (image clé →
clip muet, durée ajustée) → `LipSync` (plans à réplique à l'écran : clip + voix) → montage.

## Complexity Tracking

Aucun écart à la constitution.
