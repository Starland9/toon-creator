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

1. **Empreinte des voix** (e849ba8) : deux personnages disant la même réplique partageaient la
   même prise en cache, donc le second recevait la voix du premier. Corrigé, avec un test vérifié
   par mutation.
2. **Noms de dossiers** (b3d1d89) : l'identifiant court venait de l'horodatage de l'UUID v7, ce
   qui provoquait des collisions. Il utilise maintenant la partie aléatoire.
3. **Budget compté deux fois** (f5eaa01) : pendant le traitement de fin d'un job, sa dépense
   comptait à la fois dans le réservé et dans le registre. Les lip-sync étaient alors refusés à
   tort quand le plafond était égal au coût confirmé.
4. **Journaux** (940990d) : un message d'erreur s'affichait au premier démarrage. Trouvé en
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
  (89854d4), nécessaire aux écrans.

## Détail des tâches

| Tâche(s) | Commit(s) | Remarques |
|----------|-----------|-----------|
| T001–T005 Setup | d98370d, 1ecb39a, 76995ed, 42f859b, 70dcf07 | workspace Cargo, 9 crates, Tauri 2.12 + React 19, Biome/Vitest, médias factices |
| T006–T011 Domaine + catalogue | 884cc1b, b987056, 1939b48, dfd21a3, aa1e962, 6ffbc64 | machine à états, validations traduisibles ; coûts calculés en entiers |
| T012–T019 Secrets, HTTP, fournisseurs, stockage, SQLite, sonde, kit de test | 2007fc0, 6b0e22d, dff3969, 432c2eb, f140860, 6f3ed0b, 4a84c0d, 58fd450 | redirections limitées à la même origine ; faux serveurs stricts |
| T020–T025 Moteur, file de travaux, shell, interface | 0a28025, 1b46798, 5772f11, 8047388, b64fb66, d52b473 | reprise sans renvoi ; serveur média local (la lecture `<video>` via `asset://` ne marche pas sous WebKitGTK) |
| T026–T031 US1 | 86d7179, 70c8b30, 3088621, 8ce8f1c, 53f0d9c, 2a1fef6 | audit des secrets = 0 |
| T032–T038 US2 | 8262493, 53724d8, e08a1b3, 0666146, 7234f64, 38889a6 + 0dac584, 49c3a64 | endpoints de voix vérifiés dans la doc officielle |
| T039–T043 US3 | a4f8844, fa58b5b, b7cfdec, 7161a64, 9016c2b | |
| T044–T049 US4 | a710822, b9df28d, c688f72, 50e0b79, eac07cd, e442239 | |
| T050–T053 US5 | 22d8185, 234160c, 2b7b950, c8bf130 | |
| T054–T062 US6 | 0974fe5, 9f01599, bbbc4d0, 892347b, 4fb6c94 + 7c2e001, 3678ba5, ddeec05, f2456da, 361b88b | rendu vérifié : −14,0 LUFS, logo et sous-titres en zone sûre |
| T063–T066 US7–US9 | 60f729c + 67a04de, 9e2f7ab, e6b7076, d2cd22b | |
| T067–T069 Finition | 4f85911, 86fff1a + a05ff94, (ce commit) | bout en bout, journaux, README, validation |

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
