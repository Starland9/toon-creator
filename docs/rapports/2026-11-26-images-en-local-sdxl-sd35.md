# Rapport : générer les images clés en local (SDXL, SD 3.5 et alternatives)

*26 novembre 2026. Recherche web et vérification de ton PC, sans rien installer ni payer.*

## La réponse courte

**Ni SDXL ni SD 3.5 ne remplaceraient bien Seedream pour tes images clés.** Ce sont des modèles
« texte → image ». Or chaque image clé de l'app part de **tes dessins de référence** pour garder
Mr Lonely, Bleu et l'équipe identiques d'un plan à l'autre. Avec SDXL ou SD 3.5, il faudrait des
modules en plus (IP-Adapter, ou entraîner un modèle par personnage), et la ressemblance serait
moins bonne qu'aujourd'hui.

**L'économie serait petite.** Une image clé Seedream coûte environ 0,04 à 0,05 $, soit environ
0,80 $ pour un épisode de 15 plans. C'est 5 % du prix d'un épisode : la vidéo en fait environ 80 %.

**Si tu veux quand même des images en local, la bonne piste est FLUX.2 [klein] 4B**, plus récent.
Il accepte jusqu'à 4 images de référence, il est sous licence Apache 2.0 (usage commercial libre)
et il tourne avec stable-diffusion.cpp sur Vulkan, la même technique que ton service `voix`.
Je te propose de le tester en 1 h avant de décider.

## Ton PC

| Élément | Valeur | Conséquence |
|---|---|---|
| Carte graphique | AMD Radeon RX 6600 / 6600 XT, 8 Go | la plupart des outils d'images sont faits pour NVIDIA |
| Processeur | Intel Core i7-11700KF, 16 fils | |
| Mémoire | 31 Go | assez pour décharger une partie d'un modèle |
| Disque libre | 329 Go | assez pour plusieurs modèles de 5 à 20 Go |
| Ton service `voix` | tourne sur Vulkan (binaires de type ggml) | c'est la méthode qui marche sur ta carte |

Sur une RX 6600, **ROCm** (l'équivalent AMD de CUDA) n'est pas officiellement pris en charge. Il
faut une astuce (`HSA_OVERRIDE_GFX_VERSION=10.3.0`) qui marche selon les versions, et provoque
parfois des plantages avec ROCm 7. **Vulkan avec stable-diffusion.cpp** est plus sûr : c'est ce
que tu utilises déjà pour tes voix.

Avec 8 Go, ta carte ne peut pas garder une voix et un modèle d'image chargés en même temps. Ça
tombe bien : l'app fait déjà les voix **avant** les images clés. Il suffirait de décharger le
moteur de voix entre les deux.

## SDXL et SD 3.5 en détail

| | SDXL (2023) | SD 3.5 Medium (2024) | SD 3.5 Large (2024) |
|---|---|---|---|
| Taille | ~2,6 milliards de paramètres (U-Net) | ~2,5 milliards (MMDiT-X) | ~8,1 milliards |
| Résolution | 1024×1024 | 0,25 à 2 mégapixels | ~1 mégapixel |
| Sur 8 Go de mémoire vidéo | juste : un cas signalé sur RX 6600 où le modèle prend presque toute la mémoire | possible, avec des compromis | trop gros sans forte compression |
| Respect de la consigne | moyen | meilleur (encodeur T5) | meilleur |
| Reprendre un perso d'après une image | non : il faut IP-Adapter ou un modèle entraîné par perso | non, et peu de modules disponibles | non |
| Écosystème (styles cartoon, modules) | énorme | plus petit | plus petit |
| Licence | CreativeML Open RAIL++-M : usage commercial permis, avec une liste d'usages interdits | Stability Community License : gratuit sous 1 M$ de revenu annuel, licence payante au-delà | idem |

**Vitesse sur ta carte :** je n'ai trouvé **aucune mesure fiable** sur une RX 6600. Un ancien
banc d'essai (Tom's Hardware) n'arrivait même pas à générer une image SDXL sur une RX 6600 avec
l'interface web classique. Seule ta propre mesure tranchera.

## Les modèles plus récents qui partent d'images de référence

| Modèle | Licence | Références | Mémoire vidéo | Avec stable-diffusion.cpp |
|---|---|---|---|---|
| **FLUX.2 [klein] 4B** | **Apache 2.0** (commercial libre) | jusqu'à 4 images | ~8 Go selon le dépôt GitHub, ~13 Go selon la fiche officielle ; FP8 = jusqu'à 40 % de moins | oui (depuis janvier 2026) |
| Qwen-Image-Edit-2511 | Apache 2.0 | plusieurs images | trop lourd : ~16 à 20 Go même compressé, ou 10 Go + 64 Go de mémoire | oui (série Qwen Image Edit) |
| Z-Image-Turbo | Apache 2.0 | non (texte → image) ; la version « Edit » annoncée n'est pas confirmée | ~8 Go en FP8 | oui |
| FLUX.2 [dev], klein 9B | **non commercial** | oui | | à écarter pour ta chaîne |

**Un avantage du local : aucun filtre de contenu.** Aujourd'hui, fal a refusé plusieurs demandes
sans explication, probablement à cause de Bleu ou de logos de marque. Un modèle local ne refuse
rien. Ça ne règle pas le risque de droits d'auteur, que je t'ai déjà signalé pour Bleu.

## Ce que je recommande

1. **Garder Seedream pour les images clés.** C'est fiable avec tes références, rapide (20 à 60 s)
   et presque gratuit (0,80 $ par épisode).
2. **Si tu veux tester le local :** un essai d'environ 1 h avec FLUX.2 [klein] 4B sur ta RX 6600,
   par stable-diffusion.cpp en Vulkan. On compilerait stable-diffusion.cpp, on téléchargerait le
   modèle quantifié (~5 à 10 Go), puis on générerait 3 images clés avec tes dessins de Mr Lonely.
   On mesurerait le temps, la ressemblance et la mémoire, et on comparerait à Seedream. Si c'est
   bon, on ajouterait un service « images locales » dans l'app, exactement comme le service `voix`
   : sans clé, à 0 $, avec une adresse réglable.
3. **Pour vraiment baisser le coût d'un épisode, il faut viser la vidéo** (80 % du prix). Kling 4.0
   Flash le fait déjà (−40 %). La vidéo en local sur 8 Go AMD n'est pas étudiée ici.

**Une découverte au passage :** tu as aussi `crispasr` dans `~/Dev/ai/voxtral-tts`, qui fait de la
reconnaissance vocale en local. Il pourrait donner l'horodatage mot à mot des voix Voxtral et Ming.
Les sous-titres karaoké seraient alors aussi précis qu'avec ElevenLabs. À étudier.

## Sources

- stable-diffusion.cpp, modèles pris en charge : [README](https://github.com/leejet/stable-diffusion.cpp/blob/master/README.md), [DeepWiki](https://deepwiki.com/leejet/stable-diffusion.cpp/1.2-supported-models)
- SDXL sur RX 6600 en Vulkan (mémoire saturée) : [ticket #563](https://github.com/leejet/stable-diffusion.cpp/issues/563) ; ancien banc d'essai : [Tom's Hardware](https://www.tomshardware.com/pc-components/gpus/stable-diffusion-benchmarks)
- SD 3.5 : [annonce Stability](https://stability.ai/news/introducing-stable-diffusion-3-5), [fiche SD 3.5 Medium](https://huggingface.co/stabilityai/stable-diffusion-3.5-medium), [licences Stability](https://stability.ai/license)
- Licence SDXL (CreativeML Open RAIL++-M) : [texte](https://huggingface.co/common-canvas/CommonCanvas-XL-C/blob/main/LICENSE.md), [analyse](https://medium.com/@promptingpixels/can-stable-diffusion-models-be-used-for-commercial-use-it-depends-eedd89272245)
- FLUX.2 [klein] : [annonce BFL](https://bfl.ai/blog/flux2-klein-towards-interactive-visual-intelligence), [fiche 4B](https://huggingface.co/black-forest-labs/FLUX.2-klein-4B), [README GitHub](https://raw.githubusercontent.com/black-forest-labs/flux2/HEAD/README.md)
- Qwen-Image-Edit-2511 : [fiche officielle](https://huggingface.co/Qwen/Qwen-Image-Edit-2511), [GGUF](https://huggingface.co/unsloth/Qwen-Image-Edit-2511-GGUF), [workflow 10 Go](https://civitai.com/models/2247803/qwen-image-edit-2511)
- Z-Image-Turbo : [guide](https://tech-insider.org/z-image-turbo-local-setup-2026), [fiche](https://huggingface.co/mrfakename/Z-Image-Turbo/blob/main/README.md)
- ROCm sur RX 6600 : [ROCm #2527](https://github.com/ROCm/ROCm/issues/2527), [forum Framework](https://community.frame.work/t/anybody-tried-running-image-generation-e-g-stable-diffusion-xl-3-5-or-similar-on-linux/76932), [rentry AMD](https://rentry.co/amd-stable-diffusion)
- Modèles open source en 2026 : [pinggy](https://pinggy.io/blog/best_free_open_source_ai_image_generators_to_self_host/)
