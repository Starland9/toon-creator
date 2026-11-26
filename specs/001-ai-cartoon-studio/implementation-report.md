# Rapport d'implémentation — exécution de nuit (2026-11-25 → 26)

## En bref

- **Les 69 tâches sont terminées et commitées** (un commit local par tâche, aucun push).
- **Tous les tests passent** : 1 622 tests Rust (1 ignoré : le test du vrai trousseau, lancé à
  part et passé), 442 tests de l'interface. Clippy `-D warnings` propre, formatage propre,
  `cargo deny` : licences, interdictions et sources OK.
- **L'application se lance** : vérifié dans une vraie fenêtre (écran virtuel). Le moteur, le
  serveur média et les journaux démarrent ; capture : [app-home.png](./app-home.png).
- **Aucun appel payant** n'a été fait : tous les services sont simulés par de faux serveurs.
- **Le parcours complet est prouvé par un test de bout en bout** (`crates/tc-cli/tests/e2e_pipeline.rs`) :
  idée → script → voix + images clés → vidéos + lip-sync → montage → MP4 1080×1920 + couverture +
  texte de publication. Il inclut un plantage forcé pendant la génération vidéo, suivi d'une
  reprise : **4 clips facturés, pas un de plus**. Une relance n'achète rien, et l'audit ne trouve
  **aucune clé** dans le workspace, les journaux, les exports ni les sorties.
- **Règles respectées** : au maximum 3 agents en parallèle, **Sonnet pour toutes les tâches**
  (aucune escalade vers Opus n'a été nécessaire).

## Ce qui a été construit

| Récit | État | Points clés |
|-------|------|-------------|
| US1 Services et clés | ✅ | clés dans le trousseau uniquement ; vérification ; modèle par étape avec prix |
| US2 Séries et personnages | ✅ | bible, personnages importés, voix (bibliothèque, création sur description, clonage avec consentement), décors, habillage (logo, générique, carton de fin), musiques de série |
| US3 Script | ✅ | génération automatique, éditeur glisser-déposer, bouton « Scinder » pour les répliques trop longues, estimation de l'épisode, mémoire des 10 derniers épisodes |
| US4 Voix + storyboard | ✅ | voix → durées exactes → images clés avec références ; régénération (coût affiché avant) ; import de son image/clip ; validation avec confirmation du coût vidéo |
| US5 Vidéo + lip-sync | ✅ | lancement automatique, lip-sync des répliques à l'écran, plafond respecté, reprise après fermeture sans repayer |
| US6 Montage + export | ✅ | timeline, aperçu, retouches, musique avec ducking, sous-titres karaoké en zone sûre, export 1080×1920 (−14 LUFS) + couverture + publication, sans aucun appel payant |
| US7 Dépenses | ✅ | par épisode, par étape, par service, écart estimé/réel ; plafond par défaut |
| US8 Catalogue extensible | ✅ | `~/ToonCreator/catalog.override.json`, rechargeable depuis les Réglages |
| US9 FR/EN | ✅ | bascule sans redémarrage ; tests de parité des clés ; aucune chaîne en dur |
| CLI `toon` | ✅ | `doctor`, `catalog`, `estimate`, `render`, `ledger`, `run --until` |

## Bugs trouvés et corrigés pendant la nuit

1. **Empreinte des voix** (b62fa69) : deux personnages disant la même réplique partageaient la
   même prise en cache, donc le second recevait la voix du premier. Corrigé, avec un test vérifié
   par mutation.
2. **Noms de dossiers** (b6e203b) : l'identifiant court venait de l'horodatage de l'UUID v7, ce
   qui provoquait des collisions. Il utilise maintenant la partie aléatoire.
3. **Budget compté deux fois** (93cce7b) : pendant le traitement de fin d'un job, sa dépense
   comptait à la fois dans le réservé et dans le registre. Les lip-sync étaient alors refusés à
   tort quand le plafond était égal au coût confirmé.
4. **Journaux** (a7ce1f2) : un message d'erreur s'affichait au premier démarrage. Trouvé en
   lançant la vraie application.

## Décisions prises sans toi (à relire)

- Un job « à vérifier » (délai dépassé après envoi, donc peut-être facturé) reste compté dans le
  budget réservé tant que tu ne l'as pas résolu.
- Les musiques et bruitages générés sont des fichiers dans `media/` ou `music/`.
- Les écoutes de voix (bibliothèque ou création) ne sont pas inscrites au registre des dépenses
  (elles n'appartiennent à aucun épisode). Elles sont plafonnées à 500 caractères et mises en
  cache. Leur coût est affiché avant chaque écoute.
- Régénérer une vidéo avec la même consigne et le même modèle donne le même résultat, gratuitement
  depuis le cache. L'interface explique qu'il faut changer la consigne ou le modèle.
- Modèles par défaut : Claude Sonnet 5 (script), ElevenLabs Multilingual v2 (voix),
  Nano Banana Pro (images clés), Kling 4.0 en 720p (vidéo, remise à l'échelle en 1080×1920),
  Kling Lip-sync, Eleven Music. Estimation pour un épisode de 75 s : **16 à 20 $**. Plafond par
  défaut : 25 $. Tout se change dans les Réglages.

## À vérifier avec toi (vraies clés)

- **Premier essai réel** : suis `quickstart.md` §5. Commence par un épisode court (30 à 45 s) et
  un plafond bas (10 $) pour valider la chaîne à moindre coût.
- **Clonage de voix** : ElevenLabs ne documente pas le plan requis. Le message « plan
  insuffisant » repose sur des retours d'utilisateurs, à confirmer.
- **Coût réel contre coût estimé** (objectif ±20 %) : à mesurer sur le premier épisode réel, via
  l'écran Dépenses.
- **Limites connues** : on ne peut pas encore remplacer la musique d'un épisode par une autre
  musique de la série (seulement importer, générer ou retirer). Un sous-titre vidé revient au
  texte de la voix. Le coût du script (≈ 0,05 $) n'est affiché qu'une fois l'épisode créé.

## Ménage pour toi

- Le dossier vide `~/ToonCreator` (logs/, series/, toon.db) a été créé par erreur par un test à
  23:58. Le bug est corrigé. Je ne l'ai pas supprimé, car c'est aussi l'emplacement par défaut de
  tes projets. Supprime-le si tu veux repartir de zéro : `rm -rf ~/ToonCreator`.
- **Fait (2026-11-26)** : le dossier `assets/` (tes dessins et le générique) est retiré du dépôt
  et de tout l'historique git, et ignoré par git. Les fichiers restent sur ton disque. Les tests
  utilisent maintenant des images et une chanson générées par `tc-testkit`.
- `cargo-deny` 0.22 exige rustc 1.95, alors qu'on est en 1.93 : un binaire 0.21.0 a été copié dans
  `~/.cargo/bin/cargo-deny`.
- Le personnage bleu ressemble beaucoup à un héros de dessin animé connu, ce qui présente un risque
  de signalement pour droits d'auteur sur TikTok.

## Écarts de méthode

- Le TDD strict (tests écrits d'abord) n'a pas été respecté par quelques agents en début de nuit
  (T015, T017, T018, une partie de T056 et T061) : leurs tests ont été écrits en même temps que le
  code. Ces tests existent et passent. Les tâches suivantes ont toutes suivi le TDD strict, souvent
  avec des vérifications par mutation.
- Quelques commandes et fonctions ont été ajoutées en cours de route pour respecter la règle
  « coût affiché avant tout paiement » : `element_estimate`, `media_estimate`,
  `voice_design_estimate`, `series_music_estimate`. Elles sont documentées dans les contrats.
- Une étape hors des 69 tâches a été ajoutée : l'export des types du domaine vers TypeScript
  (40257de), nécessaire aux écrans.

## Détail des tâches

| Tâche(s) | Commit(s) | Remarques |
|----------|-----------|-----------|
| T001–T005 Setup | 3d774ec, 580c8d8, e35888e, e8fcd23, 911fde7 | workspace Cargo, 9 crates, Tauri 2.12 + React 19, Biome/Vitest, médias factices |
| T006–T011 Domaine + catalogue | 8ae6588, bda1389, a7b1a68, 84be934, d853aa3, e9bdbc2 | machine à états, validations traduisibles ; coûts calculés en entiers |
| T012–T019 Secrets, HTTP, fournisseurs, stockage, SQLite, sonde, kit de test | a062a20, 2171de0, 1c82deb, ac95850, 6c0e981, 940a09b, 8001fe8, 8bc7a6e | redirections limitées à la même origine ; faux serveurs stricts |
| T020–T025 Moteur, file de travaux, shell, interface | 8643b4b, 9c4848b, 5d9bd96, d2b4c6e, ad779f5, ace877d | reprise sans renvoi ; serveur média local (la lecture `<video>` via `asset://` ne marche pas sous WebKitGTK) |
| T026–T031 US1 | 8c5beea, bcb96c3, 560d3eb, a3abb79, c55a97a, dc0a03f | audit des secrets = 0 |
| T032–T038 US2 | 725c736, 72fadcb, 07ba67a, b3098e1, 7d89be1, bebf6d0 + 7750035, 2f0106d | endpoints de voix vérifiés dans la doc officielle |
| T039–T043 US3 | aad5e53, 9d171ca, b5c95c4, aa9a288, bcb51a1 | |
| T044–T049 US4 | 431c9b2, 58fccc1, cbd1946, 46c5e86, 1544b28, f472a5e | |
| T050–T053 US5 | a42af51, c9770d2, 30b87df, 0230d44 | |
| T054–T062 US6 | 13fcdf9, aa9ba28, ea92105, 26cd4e2, a95601a + 290f950, 449e9ee, e8b0f8b, 3b57bfd, 565d0cb | rendu vérifié : −14,0 LUFS, logo et sous-titres en zone sûre |
| T063–T066 US7–US9 | 611cc01 + 2539e92, 2998bb5, 2de0a84, 0b9522d | |
| T067–T069 Finition | b219f72, 245b152 + f8a92a5, (ce commit) | bout en bout, journaux, README, validation |

## Convergence du 2026-11-26 : générique et carton de fin en vidéo (T070–T075)

Demande : utiliser une vidéo (l'affiche de la chaîne animée par l'IA) comme générique. La spec
est amendée (clarification 2026-11-26, FR-008c), `/speckit-converge` a ajouté la Phase 13, et
`/speckit-implement` l'a exécutée (agents Sonnet, au plus 2 en parallèle, aucun appel payant).

| Tâche | Commit | Remarques |
|-------|--------|-----------|
| Spec + tâches | dc924c7 | |
| T070 Domaine | dc1faef | champ `media` (ancienne clé `image` lue, désérialisation écrite à la main pour garder un type TS simple), `AssetPath::is_video()` |
| T072 Rendu | a1e6d5a | vidéo ajustée sur fond flou (`gblur`), son retiré, dernière image tenue ou coupe ; 2 vrais rendus testés |
| T071 Moteur | f78bbce | import vidéo sondé avant remplacement ; durée = extrait, sinon vidéo, sinon 3 s / 2 s ; une image qui remplace une image garde la durée réglée à la main |
| T073 Tauri | 2785636 | liaisons TS régénérées ; vignette vidéo dans la timeline du montage |
| T074 Habillage | af3e7c3 | sélecteur et dépôt images + vidéos, aperçu `<video>`, durée affichée, textes FR/EN |
| T075 Docs | e5d34f8 | README, quickstart |

Validation : formatage OK, clippy 0 avertissement, **1 647 tests Rust** (1 ignoré : trousseau
réel), typecheck, lint, **450 tests de l'interface**, build de l'interface OK. À vérifier dans
la vraie fenêtre : la vignette vidéo de la timeline (première image via `preload="metadata"`).

## Convergence du 2026-11-26 (2) : service de voix local « voix » (T076–T083)

Demande : générer les voix gratuitement avec le service local du créateur (Voxtral + Ming,
http://127.0.0.1:8767). Spec amendée (FR-005, FR-040, FR-041), Phase 14 ajoutée par
`/speckit-converge`, exécutée par `/speckit-implement` (agents Sonnet, au plus 3 en parallèle).

| Tâche | Commit | Remarques |
|-------|--------|-----------|
| Spec + tâches | 76b24ff | licence Voxtral CC BY-NC 4.0 (non commercial) signalée ; Ming MIT |
| T076 Catalogue | 5e68902 | `license { name, commercialUse }`, modèles `voix/voxtral` et `voix/ming` à 0 $ |
| T077 Voix liée à son modèle | ca11502 | `VoiceAssignment.model` ; estimation alignée ; toutes les voix contrôlées avant le premier envoi |
| T078 Adaptateur | 87a28d8 | sans clé ni en-tête d'autorisation ; description Ming portée par l'identifiant à l'appel |
| T079–T080 Service sans clé | 1c09f81 | adresse réglable sans redémarrage, vérification `/etat`, une synthèse à la fois |
| T081 Export (moteur) | 1077ce8 | export refusé sans confirmation si une prise active vient d'un modèle non commercial |
| T081–T082 Interface | b374288 | carte « Voix locale », badges « non commercial », voix Ming décrite gratuite, dialogue d'export |
| T083 Docs | a50341e | README, quickstart |

Validation : clippy 0 avertissement, **1 771 tests Rust** (1 ignoré : trousseau réel), `cargo deny`
OK, typecheck, lint, **484 tests de l'interface**, build OK.

**Incident** : pendant T079, un test du shell a ouvert le vrai `~/ToonCreator` (réglages sans
`workspaceDir`) et a écrit `providers.voix` dans le vrai `settings.json` après un `GET /etat` gratuit
au vrai service. L'agent a retiré l'entrée et le test utilise désormais un dossier temporaire ; les
tests de la CLI pointent `voix` vers une adresse morte. Vérifié ensuite : `settings.json` valide.

Écarts : quelques tests de T079 et T082 écrits en même temps que le code (pas de « rouge » observé).
Limite : le badge d'une voix Voxtral déjà attribuée disparaît si le service est arrêté (le
dialogue d'export, lui, lit tout le catalogue).

## Validation finale (T069, quickstart.md §1–§4)

| Vérification | Résultat |
|--------------|----------|
| `cargo fmt --all --check` | ✅ |
| `cargo clippy --workspace --all-targets -- -D warnings` | ✅ 0 avertissement |
| `cargo test --workspace` | ✅ 1 622 réussis, 0 échec, 1 ignoré (trousseau réel, passé à part) |
| `cargo deny check licenses bans sources` | ✅ |
| `pnpm -C app typecheck` / `lint` / `test` | ✅ / ✅ / ✅ 442 tests |
| `pnpm -C app tauri build --debug --no-bundle` | ✅ |
| `toon doctor` (réel) | ✅ ffmpeg 6.1.1 + libass, trousseau disponible, catalogue 21 modèles, 0 avertissement |
| Lancement de l'application (écran virtuel) | ✅ fenêtre affichée, moteur + serveur média + journaux démarrés |
| §3 Scénarios par récit | ✅ couverts par les tests d'intégration et de bout en bout |
| §4 Audit des secrets | ✅ 0 clé trouvée (test de bout en bout) |
| §5 Essai réel payant | ⏳ à faire avec toi |
