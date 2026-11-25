# Rapport d'implémentation — exécution de nuit (2026-11-25 → 26)

Règles appliquées : 3 sous-agents maximum en parallèle, modèle Sonnet (Opus seulement si justifié
ci-dessous), aucun appel payant (faux serveurs uniquement), un commit local par tâche, aucun push.
L'orchestrateur vérifie chaque tâche (tests, clippy) avant de la cocher et de la commiter.

## Avancement

| Tâche | État | Commit | Remarques |
|-------|------|--------|-----------|
| T001 Workspace Cargo | ✅ | d98370d | `deny.toml` : 2 licences permissives ajoutées (LLVM-exception, CDLA-Permissive-2.0) requises par tauri/rustls |
| T002 Squelette des crates | ✅ | 1ecb39a | 9 crates, dépendances internes acycliques |
| T003 Application Tauri | ✅ | 76995ed (front) + 42f859b | React 19 / Vite 8 / TS 6 / Tailwind 4 / shadcn ; shell Tauri 2.12 + tauri-specta ; `tauri build --debug` OK |
| T004 Outillage frontend | ✅ | (avec 76995ed) | Biome, Vitest |
| T005 Médias factices | ✅ | 70dcf07 | 7 tests |
| T006–T009 Domaine | ✅ | 884cc1b, b987056, 1939b48, dfd21a3 | 112 tests ; machine à états complète ; validations avec codes traduisibles |
| T010–T011 Catalogue + coûts | ✅ | aa1e962, 6ffbc64 | 30 tests ; arrondi au micro-dollar supérieur, calcul entier sans bruit flottant |
| T015, T017 Workspace + SQLite | ✅ | 432c2eb, 6f3ed0b | 99 tests ; WAL, garde d'état optimiste sur les jobs, tables STRICT |
| T018 Sonde ffprobe | ✅ | 4a84c0d | 22 tests sur ffmpeg 6.1.1 réel (libass détecté) |
| T012 Secrets | ✅ | 2007fc0 | 8 tests + test trousseau réel (gnome-keyring) passé |
| T013 HTTP + erreurs | ✅ | 6b0e22d | 32 tests ; redirections limitées à la même origine (une clé ne part jamais ailleurs) |
| T014 Interface fournisseurs | ✅ | dff3969 | 82 tests ; correspondance des paramètres testée sur les vraies entrées du catalogue |
| T054–T055 Timeline + ASS | ✅ | 0974fe5, 9f01599 | 84 tests (TDD) ; logo masqué sur générique/carton de fin |
| T016 Séries/épisodes sur disque | ✅ | f140860 | 150 tests stockage (TDD) ; import par signature réelle, chemins hors workspace refusés |
| T019 Kit de test | ✅ | 58fd450 | 65 tests ; faux serveurs stricts (auth exigée, URLs fal non reconstruites) |
| T056 Rendu ffmpeg | ✅ | bbbc4d0 | 145 tests rendu ; sortie vérifiée : 1080×1920 H.264/AAC, −14,0 LUFS, logo et sous-titres en zone sûre |
| T026–T028 Vérification des clés | ✅ | 86d7179, 70c8b30, 3088621 | 157 tests fournisseurs (TDD) ; les clés collées sont nettoyées (retours à la ligne) |

## Écarts de méthode

- Quelques agents ont écrit tests et code ensemble au lieu du TDD strict (tests d'abord) : T015, T017, T018. Les tests existent et passent ; le TDD strict est rappelé explicitement aux tâches suivantes.
- Décision : musiques et bruitages générés = fichiers dans `media/`/`music/` référencés par chemin (data-model.md mis à jour).

## Escalades vers Opus

Aucune pour l'instant.

## Points à vérifier avec toi (vraies clés, choix produit)

- Renommer les fichiers de `assets/characters/` (ils contiennent un numéro de téléphone) avant tout push.
