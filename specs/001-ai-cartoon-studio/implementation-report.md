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
| T020–T022 Moteur, cache, budget | ✅ | 0a28025, 1b46798, 5772f11 | 76 tests (TDD) ; 6 demandes concurrentes contre un plafond qui en permet 2 → exactement 2 admises |
| T032, T039 Voix + script (fournisseurs) | ✅ | 8262493, a4f8844 | horodatage mot à mot ; JSON strict ; coût réel OpenRouter |
| T044, T045, T050 fal | ✅ | a710822, b9df28d, 22d8185 (+ audio fal 4fb6c94) | 287 tests fournisseurs ; un job payant n'est jamais abandonné sur une erreur passagère |
| T023 File des travaux | ✅ | 8047388 | 64 tests de scénarios (TDD) : reprise après redémarrage sans nouvel envoi, ambigu → à vérifier, budget, cache, concurrence ; moteur : 202 tests |
| T024 Shell Tauri | ✅ | b64fb66 | 55 tests ; serveur média local (Range, jeton, refus hors workspace) ; fenêtre testée sous xvfb |
| T040, T046 Prompts | ✅ | fa58b5b, c688f72 | 52 tests (TDD, snapshots relus) ; prompts dans la langue de la série |
| (étape ajoutée) Types TS | ✅ | 89854d4 | feature `specta` sur domaine/catalogue, DTO d'événements côté shell |
| T025 Coquille de l'interface | ✅ | d52b473 | 86 tests Vitest ; navigation, i18n FR/EN, événements, tiroir des travaux |
| T029 Service des fournisseurs | ✅ | 8ce8f1c | 36 tests ; audit des secrets du workspace : 0 clé trouvée (SC-006) |
| T057 Publication + couverture | ✅ | 892347b | couverture 1080×1920 vérifiée sur ffmpeg réel, titre dans la zone sûre |
| T058 Musique + bruitages | ✅ | 4fb6c94 + 7c2e001 | fal + ElevenLabs |
| T033 Service des séries | ✅ | 53724d8 | 25 tests ; écoutes de voix non comptées dans le registre des dépenses (pas d'épisode associé), plafonnées à 500 caractères et mises en cache |
| Correctif empreinte voix | ✅ | e849ba8 | bug trouvé par un agent : deux voix sur la même réplique partageaient le cache ; corrigé + test de régression (vérifié par mutation) |
| T030–T031 Réglages (US1 terminé ✅) | ✅ | 53f0d9c, 2a1fef6 | 86 tests Rust app + 122 tests Vitest ; le premier récit fonctionne de bout en bout |
| T041 Pipeline du script | ✅ | b7cfdec | 27 tests ; création → génération automatique ; estimation = ce qui reste à générer |
| Correctif dossiers | ✅ | b3d1d89 | bug trouvé par un agent : l'id court venait de l'horodatage UUID v7 (collisions de dossiers) ; corrigé |
| T036 Création + clonage de voix | ✅ | 7234f64 | endpoints vérifiés dans la doc officielle ; erreur « plan insuffisant » non documentée par ElevenLabs (déduite de retours tiers) |
| T037 (moteur) Voix créées/clonées + musiques de série | ✅ partiel | 38889a6 | 21 tests ; consentement obligatoire avant toute copie ou appel ; commandes Tauri à faire avec T038 |
| T047 Storyboard | ✅ | 50e0b79 | 25 tests d'intégration ; une régénération à l'identique d'une voix = cache gratuit ; double-clic sur « régénérer » refusé (pas de double facturation) |
| T034–T035 Séries (UI) | ✅ | e08a1b3, 0666146 | 103 tests Rust app + 168 Vitest ; non vérifié visuellement dans la vraie fenêtre |
| T059 Montage + export (moteur) | ✅ | 3678ba5 | 32 tests sur vrais rendus ffmpeg ; export = vidéo + couverture + publication dans un dossier daté jamais écrasé ; aucun appel payant |
| T051 Vidéo + lip-sync | ✅ | 234160c | 24 tests ; reprise après redémarrage : 3 jobs repris, 0 nouvel envoi ; plafond atteint en cours : les plans lancés se terminent |
| Correctif budget réservé | ✅ | f5eaa01 | bug trouvé par un agent : un job facturé était compté 2 fois quelques instants → lip-sync refusés à tort ; corrigé + test |
| T063/T065 (moteur) Dépenses + catalogue | ✅ partiel | 60f729c | 24 tests ; commandes Tauri à ajouter avec l'écran Dépenses |
| T042–T043 Épisode + script (US3 terminé ✅) | ✅ | 7161a64, 9016c2b | 117 tests Rust app + 222 Vitest ; bouton « Scinder » pour les répliques trop longues (FR-012) |
| T062 CLI `toon` | ✅ | 361b88b | 39 tests ; parcours complet script → storyboard → vidéo → rendu ; une relance n'achète rien |
| T068 (moteur) Journaux + README + licences | ✅ partiel | 86fff1a | secrets masqués dans les journaux (vérifié par mutation) ; `cargo deny` : licences OK ; branchement shell en cours |
| T067 Test de bout en bout | ✅ | 4f85911 | plantage simulé (SIGKILL) pendant le suivi des vidéos → reprise : 4 clips facturés au total, pas un de plus ; 15 lignes de dépenses exactes ; rendu final conforme ; audit des clés : 0 |
| T048–T049 Storyboard (UI) | ✅ | eac07cd, e442239 | 169 tests Rust app + 48 Vitest dédiés ; coût d'une régénération affiché avant lancement (commande ajoutée) |
| T037–T038 Voix créées/clonées + musiques (US2 terminé ✅) | ✅ | 0dac584, 49c3a64 | 295 Vitest ; consentement et droits vérifiés par mutation |
| T060–T061 Montage + export (UI) | ✅ | ddeec05, f2456da | 80 Vitest ; coût affiché avant toute génération de son (commande ajoutée) |
| T063–T065 Dépenses + catalogue (UI) | ✅ | 67a04de, 9e2f7ab, e6b7076 | écran Dépenses ; bouton « Recharger le catalogue » |
| T052–T053 Vidéo (UI) | ✅ | 2b7b950, c8bf130 | 30 Vitest ; « reste à générer » chiffré avant de relancer |
| T068 Journaux branchés | ✅ | a05ff94 | journaux dans `~/ToonCreator/logs/` (14 jours), secrets masqués |
| Contrôle global Rust | ✅ | — | 1 617 tests Rust du workspace verts, clippy `-D warnings` propre, fmt propre |
| T026–T028 Vérification des clés | ✅ | 86d7179, 70c8b30, 3088621 | 157 tests fournisseurs (TDD) ; les clés collées sont nettoyées (retours à la ligne) |

## Écarts de méthode

- Quelques agents ont écrit tests et code ensemble au lieu du TDD strict (tests d'abord) : T015, T017, T018. Les tests existent et passent ; le TDD strict est rappelé explicitement aux tâches suivantes.
- Décision : un job « à vérifier » (appel ambigu) compte dans le budget réservé tant qu'il n'est pas résolu (data-model.md §7).
- Décision : musiques et bruitages générés = fichiers dans `media/`/`music/` référencés par chemin (data-model.md mis à jour).

- `cargo-deny` 0.22 exige rustc 1.95 : l'agent a copié un binaire 0.21.0 (compilé pendant la nuit) dans `~/.cargo/bin/cargo-deny`.

## Escalades vers Opus

Aucune pour l'instant.

## Points à vérifier avec toi (vraies clés, choix produit)

- Une vidéo régénérée avec la même consigne et le même modèle est servie gratuitement depuis le cache (même résultat). Pour obtenir un autre clip, il faut changer la consigne ou le modèle (l'interface l'indique).
- Montage : on ne peut pas (encore) remplacer la musique d'un épisode par une autre musique de la série ; on peut l'importer, la générer ou la retirer. Un sous-titre vidé revient au texte de la voix (pour masquer, couper les sous-titres globalement).
- Le coût du script n'est affiché qu'une fois l'épisode créé (avant « Générer le script » / « Relancer ») : il n'existe pas d'estimation avant la création (≈ 0,05 $).
- Clonage de voix : ElevenLabs ne documente pas le plan requis ; le message « plan insuffisant » repose sur des retours d'utilisateurs. À vérifier avec ta vraie clé.

- Un dossier vide `~/ToonCreator` (logs/, series/, toon.db) a été créé par erreur par un test de T024 à 23:58 (bug corrigé : les tests utilisent maintenant des dossiers temporaires). L'agent n'a pas pu le supprimer et je ne l'ai pas supprimé à ta place : c'est aussi l'emplacement par défaut du workspace. Supprime-le si tu veux repartir de zéro (`rm -rf ~/ToonCreator`).
- Renommer les fichiers de `assets/characters/` (ils contiennent un numéro de téléphone) avant tout push.
