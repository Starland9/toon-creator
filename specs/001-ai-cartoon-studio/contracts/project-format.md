# Contrat — format de projet sur disque

Référence des champs : [data-model.md](../data-model.md). Ce document fixe les règles de
lecture/écriture que `tc-store` DOIT respecter.

## Règles

1. **Encodage** : UTF-8, JSON indenté 2 espaces, clés camelCase, fin de ligne `\n`.
2. **Écriture atomique** : écrire `<fichier>.tmp-<uuid>` dans le même dossier, `fsync`, puis
   `rename` sur le fichier final. Jamais d'écriture en place.
3. **Version de schéma** : `series.json` et `episode.json` commencent par `"schemaVersion": 1`.
   À la lecture : version inconnue supérieure → erreur `UnsupportedSchema` (le fichier n'est pas
   modifié) ; version inférieure → migration en mémoire, réécrite au prochain enregistrement avec
   sauvegarde `<fichier>.bak-v<N>`.
4. **Chemins** : tous relatifs au dossier du JSON qui les contient ; `..`, chemins absolus et
   liens symboliques sortant du workspace sont refusés à la lecture (`InvalidPath`).
5. **Médias importés** : copiés (jamais référencés hors du workspace), renommés
   `ref-NN.<ext>` / `<kind>-<takeId>.<ext>` ; extension conservée en minuscules ; contrôle du
   type réel par signature (magic bytes), pas seulement l'extension.
6. **Noms de dossiers** : `<slug>-<8 derniers caractères de l'id (partie aléatoire de l'UUID v7)>` ; slug ASCII minuscule,
   `[a-z0-9-]`, ≤ 40 caractères. Le renommage d'une série ne renomme pas son dossier.
7. **Secrets** : aucune propriété nommée `key`, `apiKey`, `token`, `secret`, `authorization`
   n'est jamais écrite ; un test d'audit parcourt tout le workspace après les tests de bout en bout
   et échoue si une valeur de clé de test y apparaît (SC-006).
8. **Concurrence** : une seule instance de l'application par workspace (verrou
   `workspace.lock` contenant le PID) ; une écriture d'`episode.json` passe par un verrou
   applicatif par épisode dans `tc-engine`.

## Exemple minimal — `episode.json`

```json
{
  "schemaVersion": 1,
  "id": "0193b2c4-7d1e-7c3a-9f00-1a2b3c4d5e6f",
  "seriesId": "0193b2c4-0000-7000-8000-000000000001",
  "title": "Le téléphone rose",
  "idea": "Mr Lonely découvre que son téléphone rose attire tous les regards au quartier.",
  "tone": "comique blasé",
  "targetDuration": { "minS": 60, "maxS": 90 },
  "cast": ["0193b2c4-0000-7000-8000-0000000000c1"],
  "stage": "ScriptDraft",
  "budgetCap": 25000000,
  "stageModels": {},
  "script": {
    "shots": [
      {
        "id": "0193b2c4-0000-7000-8000-0000000000a1",
        "visualDescription": "Mr Lonely debout devant le rideau jaune, téléphone rose à la main, regard en coin.",
        "framing": "Medium",
        "cameraMotion": null,
        "setId": "0193b2c4-0000-7000-8000-0000000000d1",
        "charactersPresent": ["0193b2c4-0000-7000-8000-0000000000c1"],
        "line": {
          "speaker": "0193b2c4-0000-7000-8000-0000000000c1",
          "text": "Quoi ? Vous n'avez jamais vu un homme assumer le rose ?",
          "emotion": "blasé",
          "offScreen": false
        },
        "plannedDurationS": 4.2,
        "takes": { "voice": [], "keyframe": [], "video": [], "lipsync": [] },
        "active": { "voice": null, "keyframe": null, "video": null, "lipsync": null },
        "stale": { "voice": false, "keyframe": false, "video": false, "lipsync": false },
        "trim": { "inS": 0, "outS": null },
        "sfx": []
      }
    ]
  },
  "publication": {
    "caption": "Le rose, c'est une attitude 😎",
    "hashtags": ["#humour", "#cartoon"],
    "aiLabelReminder": true
  },
  "edit": {
    "music": null,
    "voiceVolumeDb": 0,
    "sfxVolumeDb": -6,
    "subtitles": { "enabled": true, "preset": "TikTokBold", "maxWordsPerChunk": 3, "overrides": {} },
    "loudnessTargetLufs": -14,
    "brandingEnabled": { "logo": true, "intro": true, "endCard": true }
  },
  "createdAt": "2026-11-25T22:00:00Z",
  "updatedAt": "2026-11-25T22:00:00Z"
}
```
