//! The script request and the validation of its answer (FR-009, FR-010, FR-010a, FR-012).
//!
//! [`build_script_request`] turns a series (bible, style, characters, sets), an episode (idea,
//! tone, cast, target duration) and the summaries of the latest episodes into a
//! [`TextRequest`]: a system message written in the series language, a user message, and the
//! JSON schema of `contracts/script.schema.json` with its `{{CAST_IDS}}` / `{{SET_IDS}}`
//! placeholders replaced by the real ids, so that the model cannot invent a character or a set.
//!
//! [`parse_script_output`] is the other half: it checks the model's answer against the series
//! and the episode (unknown ids, speakers who are not in the shot, empty or oversized texts),
//! turns it into domain [`Shot`]s with their estimated durations, and reports what it fixed or
//! what the user should look at as [`ScriptWarning`]s.

use std::collections::HashSet;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tc_catalog::ModelSpec;
use tc_domain::{
    Capability, Character, CharacterId, Episode, Framing, Line, Publication, Series, SetId, Shot,
    ShotId, TargetDuration,
};
use tc_providers::TextRequest;

use super::{PromptError, PromptLang, truncate_chars};

/// The contract schema, with its placeholders (the single source of truth: the file of the spec).
const SCHEMA_TEMPLATE: &str =
    include_str!("../../../../specs/001-ai-cartoon-studio/contracts/script.schema.json");
const CAST_PLACEHOLDER: &str = "{{CAST_IDS}}";
const SET_PLACEHOLDER: &str = "{{SET_IDS}}";

/// Name of the structured output sent to the provider.
pub const SCHEMA_NAME: &str = "episode_script";
/// Output token budget (research.md R2: reasoning models may otherwise exhaust a smaller one).
pub const MAX_OUTPUT_TOKENS: u32 = 8000;

/// Summaries of the latest episodes handed to the model (FR-010a).
const RECENT_SUMMARIES_MAX: usize = 10;
/// Longest spoken line, in seconds: the default lip-sync model accepts clips of 10 s at most.
const MAX_LINE_DURATION_S: f32 = 10.0;
/// Slack for the float arithmetic of the estimate (141 characters make exactly 10 s).
const DURATION_EPSILON_S: f32 = 1e-3;
/// What the system prompt tells the writer: about 10 s of speech.
const LINE_CHARS_HINT: usize = 140;
/// Duration of a silent shot, in seconds (`silentDurationS`).
const SILENT_SHOT_S: (f32, f32) = (2.0, 6.0);
/// Shots in a script (`minItems` / `maxItems` of the schema).
const SHOTS_RANGE: std::ops::RangeInclusive<usize> = 3..=40;
/// Typical shot lengths used to turn a duration window into a number of shots, in seconds.
const SHOT_S_LONG: usize = 6;
const SHOT_S_SHORT: usize = 3;
/// Limits of data-model.md §5 (mirrored here: the domain keeps its constants private).
const TITLE_MAX: usize = 100;
const SUMMARY_MAX: usize = 300;
const CAPTION_MAX: usize = 2200;
const HASHTAGS_MAX: usize = 10;
const VISUAL_DESCRIPTION_MAX: usize = 1500;
const LINE_TEXT_MAX: usize = 400;

// -------------------------------------------------------------------------------------------------
// Request
// -------------------------------------------------------------------------------------------------

/// Builds the script request of `episode`.
///
/// `recent_summaries` are the summaries of the previous episodes of the series, **oldest first**;
/// blank ones are skipped and only the last 10 are sent (continuity memory, FR-010a). `spec` is
/// the text model that will run the request.
///
/// # Errors
/// [`PromptError::WrongCapability`] when `spec` is not a text model, [`PromptError::EmptyCast`]
/// when the episode has no cast, [`PromptError::CastMemberNotInSeries`] when a cast member is not
/// a character of the series.
pub fn build_script_request(
    series: &Series,
    episode: &Episode,
    recent_summaries: &[String],
    spec: &ModelSpec,
) -> Result<TextRequest, PromptError> {
    if spec.capability != Capability::Text {
        return Err(PromptError::WrongCapability {
            expected: Capability::Text,
            found: spec.capability,
        });
    }
    let cast = cast_of(series, episode)?;
    let context = Context {
        series,
        episode,
        counts: shot_counts(episode.target_duration),
        summaries: recent(recent_summaries),
        cast,
    };
    let (system, user) = match PromptLang::of(&series.language) {
        PromptLang::Fr => (system_fr(&context), user_fr(&context)),
        PromptLang::En => (system_en(&context), user_en(&context)),
    };
    let cast_ids: Vec<String> = context.cast.iter().map(|c| c.id.to_string()).collect();
    let set_ids: Vec<String> = series.sets.iter().map(|s| s.id.to_string()).collect();
    Ok(TextRequest {
        system,
        user,
        schema_name: SCHEMA_NAME.to_owned(),
        json_schema: instantiate_schema(&cast_ids, &set_ids),
        max_output_tokens: MAX_OUTPUT_TOKENS,
    })
}

/// The cast of the episode as series characters, in cast order, without duplicates.
fn cast_of<'a>(series: &'a Series, episode: &Episode) -> Result<Vec<&'a Character>, PromptError> {
    if episode.cast.is_empty() {
        return Err(PromptError::EmptyCast);
    }
    let mut seen = HashSet::new();
    let mut cast = Vec::new();
    for id in episode.cast.iter().filter(|id| seen.insert(**id)) {
        let character = series
            .character(*id)
            .ok_or(PromptError::CastMemberNotInSeries { id: *id })?;
        cast.push(character);
    }
    Ok(cast)
}

/// The non-blank summaries, trimmed, keeping the last [`RECENT_SUMMARIES_MAX`].
fn recent(summaries: &[String]) -> Vec<&str> {
    let kept: Vec<&str> = summaries
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect();
    let skip = kept.len().saturating_sub(RECENT_SUMMARIES_MAX);
    kept[skip..].to_vec()
}

/// How many shots a duration window calls for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ShotCounts {
    approx: usize,
    min: usize,
    max: usize,
}

/// A shot lasts 3 to 6 s (about 4.5 s on average): the shortest window needs `min_s / 6` shots,
/// the longest allows `max_s / 3`, and the middle of the window suggests `(min_s + max_s) / 9`.
fn shot_counts(target: TargetDuration) -> ShotCounts {
    let (lo, hi) = (usize::from(target.min_s), usize::from(target.max_s));
    let min = lo
        .div_ceil(SHOT_S_LONG)
        .clamp(*SHOTS_RANGE.start(), *SHOTS_RANGE.end());
    let max = (hi / SHOT_S_SHORT).clamp(min, *SHOTS_RANGE.end());
    let approx = ((lo + hi + 4) / 9).clamp(min, max);
    ShotCounts { approx, min, max }
}

/// The contract schema with the cast and set ids written into the enums.
///
/// * `{{CAST_IDS}}` becomes the cast ids;
/// * `{{SET_IDS}}` becomes the set ids, followed by the `null` of the contract; a series
///   without sets gets `enum: [null]` and `type: "null"`.
fn instantiate_schema(cast_ids: &[String], set_ids: &[String]) -> Value {
    let mut schema: Value =
        serde_json::from_str(SCHEMA_TEMPLATE).expect("the embedded script schema is valid JSON");
    fill_placeholders(&mut schema, cast_ids, set_ids);
    schema
}

fn fill_placeholders(value: &mut Value, cast_ids: &[String], set_ids: &[String]) {
    match value {
        Value::Object(map) => {
            for child in map.values_mut() {
                fill_placeholders(child, cast_ids, set_ids);
            }
            if map
                .get("enum")
                .is_some_and(|e| *e == Value::Array(vec![Value::Null]))
            {
                map.insert("type".to_owned(), Value::String("null".to_owned()));
            }
        }
        Value::Array(items) => {
            let mut filled = Vec::with_capacity(items.len());
            for mut item in items.drain(..) {
                match item.as_str() {
                    Some(CAST_PLACEHOLDER) => {
                        filled.extend(cast_ids.iter().cloned().map(Value::String));
                    }
                    Some(SET_PLACEHOLDER) => {
                        filled.extend(set_ids.iter().cloned().map(Value::String));
                    }
                    _ => {
                        fill_placeholders(&mut item, cast_ids, set_ids);
                        filled.push(item);
                    }
                }
            }
            *items = filled;
        }
        _ => {}
    }
}

/// What the templates need.
struct Context<'a> {
    series: &'a Series,
    episode: &'a Episode,
    cast: Vec<&'a Character>,
    summaries: Vec<&'a str>,
    counts: ShotCounts,
}

impl Context<'_> {
    fn target(&self) -> TargetDuration {
        self.episode.target_duration
    }
}

/// `- <name> (id : <id>) : <description>` line of the user message (English punctuation without
/// the space before the colons).
fn entry(lang: PromptLang, name: &str, id: impl std::fmt::Display, description: &str) -> String {
    let colon = match lang {
        PromptLang::Fr => " :",
        PromptLang::En => ":",
    };
    let description = description.trim();
    if description.is_empty() {
        format!("- {name} (id{colon} {id})")
    } else {
        format!("- {name} (id{colon} {id}){colon} {description}")
    }
}

// ---- French -------------------------------------------------------------------------------------

fn system_fr(c: &Context<'_>) -> String {
    let counts = c.counts;
    let target = c.target();
    let mut p: Vec<String> = Vec::new();
    p.push(format!(
        "Tu es scénariste de comédie pour des dessins animés verticaux (format 9:16) publiés sur \
         TikTok. Tu écris le script complet d'un épisode de la série « {} », plan par plan ; ce \
         script servira ensuite à générer les voix, les images et les vidéos.",
        c.series.name
    ));
    p.push(String::new());
    p.push(format!(
        "Langue : français ({}). Les répliques, le titre, le résumé, la légende et les hashtags \
         sont écrits dans cette langue.",
        c.series.language
    ));
    let bible = c.series.bible.trim();
    if !bible.is_empty() {
        p.extend([
            String::new(),
            "## Bible de la série".to_owned(),
            "Concept, personnalités, registre de langue, running gags : respecte-les à la lettre."
                .to_owned(),
            String::new(),
            bible.to_owned(),
        ]);
    }
    let style = c.series.style.prompt.trim();
    if !style.is_empty() {
        p.extend([
            String::new(),
            "## Style visuel de la série".to_owned(),
            style.to_owned(),
        ]);
    }
    p.push(String::new());
    p.push("## Règles".to_owned());
    p.push(
        "- Accroche : le premier plan doit capter le spectateur en moins de 2 secondes (situation \
         absurde, réplique choc ou question), sans introduction ni présentation."
            .to_owned(),
    );
    p.push(
        "- Un plan contient au plus une réplique. Un dialogue s'écrit en champ/contrechamp : un \
         plan par réplique, en alternant les personnages. Un plan sans réplique est un plan muet \
         (gag visuel, réaction, plan de coupe)."
            .to_owned(),
    );
    p.push(format!(
        "- Chaque réplique dure 10 secondes parlées au maximum (environ {LINE_CHARS_HINT} \
         caractères) ; vise plus court. Phrases naturelles, faciles à prononcer à voix haute, \
         dans le registre de la bible."
    ));
    p.push(
        "- Le champ `text` contient uniquement les mots prononcés : pas d'emoji, pas de \
         didascalie, pas de nom de personnage, pas de texte entre parenthèses ou entre \
         astérisques. Écris en toutes lettres ce qui doit être dit (nombres, abréviations)."
            .to_owned(),
    );
    p.push(
        "- N'utilise que les identifiants de personnages et de décors fournis dans le message de \
         l'utilisateur ; n'invente jamais de personnage ni de décor."
            .to_owned(),
    );
    p.push(
        "- `charactersPresent` liste les personnages visibles dans le plan. Le personnage qui \
         parle à l'écran doit y figurer ; s'il parle hors champ, mets `offScreen` à true."
            .to_owned(),
    );
    p.push(
        "- `visualDescription` décrit ce que l'on voit (action, poses, expressions, éléments du \
         décor) en une ou deux phrases, pour un modèle de génération d'images qui dessine dans le \
         style visuel de la série. Jamais de dialogue ni de texte à l'écran, et pas de \
         description physique détaillée des personnages : les images de référence la fournissent."
            .to_owned(),
    );
    p.push(
        "- `framing` : Wide (plan large), Medium (plan moyen), CloseUp (gros plan), OverShoulder \
         (par-dessus l'épaule) ou Insert (détail). Varie les cadrages. `cameraMotion` : un \
         mouvement de caméra très simple (« léger travelling avant », « plan fixe »), ou null."
            .to_owned(),
    );
    p.push(format!(
        "- Durée : un plan avec réplique dure environ le nombre de caractères de la réplique \
         divisé par 15, plus 0,6 seconde ; un plan muet dure de {} à {} secondes \
         (`silentDurationS`, null si le plan a une réplique). Pour une durée totale de {} à {} \
         secondes, prévois environ {} plans (entre {} et {} selon la longueur des répliques) et \
         vérifie que la somme des durées tombe dans cette fenêtre.",
        SILENT_SHOT_S.0,
        SILENT_SHOT_S.1,
        target.min_s,
        target.max_s,
        counts.approx,
        counts.min,
        counts.max
    ));
    p.push(format!(
        "- `title` : titre court ({TITLE_MAX} caractères maximum). `logline` : l'épisode en une \
         phrase d'accroche. `summary` : une seule phrase ({SUMMARY_MAX} caractères maximum) qui \
         résume l'épisode, chute comprise ; elle sera relue pour garder la continuité de la \
         série."
    ));
    p.push(format!(
        "- Publication : une légende TikTok accrocheuse dans la langue de la série et au plus \
         {HASHTAGS_MAX} hashtags, chacun commençant par # et composé uniquement de lettres, de \
         chiffres et de _."
    ));
    p.push(String::new());
    p.push("## Continuité de la série".to_owned());
    if c.summaries.is_empty() {
        p.push(
            "Aucun épisode précédent : c'est le premier épisode de la série. Écris un épisode \
             autonome, compréhensible sans rien connaître d'autre que la bible."
                .to_owned(),
        );
    } else {
        p.push(match c.summaries.len() {
            1 => "Résumé de l'épisode précédent :".to_owned(),
            n => format!("Résumés des {n} derniers épisodes, du plus ancien au plus récent :"),
        });
        p.extend(
            c.summaries
                .iter()
                .enumerate()
                .map(|(i, summary)| format!("{}. {summary}", i + 1)),
        );
        p.push(
            "Écris un épisode autonome, compréhensible sans avoir vu les épisodes précédents. Ne \
             répète ni leurs chutes ni leurs gags : les running gags de la bible peuvent revenir, \
             mais avec une variation nouvelle."
                .to_owned(),
        );
    }
    p.push(String::new());
    p.push(
        "Réponds uniquement avec un objet JSON conforme au schéma fourni, sans aucun texte autour."
            .to_owned(),
    );
    p.join("\n")
}

fn user_fr(c: &Context<'_>) -> String {
    let target = c.target();
    let mut p: Vec<String> = vec![format!("Idée de l'épisode : {}", c.episode.idea.trim())];
    p.push(String::new());
    let tone = c.episode.tone.trim();
    p.push(if tone.is_empty() {
        "Ton : libre, dans l'esprit de la bible de la série.".to_owned()
    } else {
        format!("Ton : {tone}")
    });
    p.push(String::new());
    p.push(format!(
        "Durée cible : {} à {} secondes, soit environ {} plans.",
        target.min_s, target.max_s, c.counts.approx
    ));
    p.push(String::new());
    p.push("Personnages de l'épisode (utilise exactement ces identifiants) :".to_owned());
    p.extend(
        c.cast
            .iter()
            .map(|ch| entry(PromptLang::Fr, &ch.name, ch.id, &ch.description)),
    );
    p.push(String::new());
    if c.series.sets.is_empty() {
        p.push(
            "Aucun décor n'est défini pour cette série : `setId` vaut toujours null.".to_owned(),
        );
    } else {
        p.push(
            "Décors de la série (utilise exactement ces identifiants, ou null pour un plan sans \
             décor précis) :"
                .to_owned(),
        );
        p.extend(
            c.series
                .sets
                .iter()
                .map(|s| entry(PromptLang::Fr, &s.name, s.id, &s.description)),
        );
    }
    p.push(String::new());
    p.push("Écris le script de l'épisode.".to_owned());
    p.join("\n")
}

// ---- English ------------------------------------------------------------------------------------

fn language_en(tag: &str, primary: &str) -> String {
    if primary.eq_ignore_ascii_case("en") {
        format!("English ({tag})")
    } else {
        format!("the language identified by the BCP-47 tag {tag}")
    }
}

fn system_en(c: &Context<'_>) -> String {
    let counts = c.counts;
    let target = c.target();
    let tag = c.series.language.as_str();
    let mut p: Vec<String> = Vec::new();
    p.push(format!(
        "You are a comedy writer for vertical cartoons (9:16) published on TikTok. You write the \
         complete script of one episode of the series \"{}\", shot by shot; the script will then \
         be used to generate the voices, the images and the videos.",
        c.series.name
    ));
    p.push(String::new());
    p.push(format!(
        "Language: {}. The dialogue, the title, the summary, the caption and the hashtags are \
         written in that language.",
        language_en(tag, c.series.language.primary_language())
    ));
    let bible = c.series.bible.trim();
    if !bible.is_empty() {
        p.extend([
            String::new(),
            "## Series bible".to_owned(),
            "Concept, personalities, register of language, running gags: follow them to the \
             letter."
                .to_owned(),
            String::new(),
            bible.to_owned(),
        ]);
    }
    let style = c.series.style.prompt.trim();
    if !style.is_empty() {
        p.extend([
            String::new(),
            "## Visual style of the series".to_owned(),
            style.to_owned(),
        ]);
    }
    p.push(String::new());
    p.push("## Rules".to_owned());
    p.push(
        "- Hook: the first shot must grab the viewer within 2 seconds (an absurd situation, a \
         punchy line or a question), with no introduction."
            .to_owned(),
    );
    p.push(
        "- A shot has at most one line of dialogue. Write conversations as shot/reverse-shot: one \
         shot per line, alternating the characters. A shot without a line is a silent shot \
         (visual gag, reaction, cutaway)."
            .to_owned(),
    );
    p.push(format!(
        "- Each line lasts 10 seconds of speech at most (about {LINE_CHARS_HINT} characters); \
         aim shorter. Natural sentences that are easy to say out loud, in the register of the \
         bible."
    ));
    p.push(
        "- The `text` field holds only the spoken words: no emoji, no stage directions, no \
         character name, no text in parentheses or between asterisks. Spell out what must be \
         said (numbers, abbreviations)."
            .to_owned(),
    );
    p.push(
        "- Use only the character ids and set ids given in the user message; never invent a \
         character or a set."
            .to_owned(),
    );
    p.push(
        "- `charactersPresent` lists the characters visible in the shot. The character who \
         speaks on screen must be in it; if they speak off screen, set `offScreen` to true."
            .to_owned(),
    );
    p.push(
        "- `visualDescription` says what is seen (action, poses, expressions, set elements) in \
         one or two sentences, for an image model that draws in the visual style of the series. \
         Never dialogue or on-screen text, and no detailed physical description of the \
         characters: the reference images provide it."
            .to_owned(),
    );
    p.push(
        "- `framing`: Wide, Medium, CloseUp, OverShoulder or Insert (detail). Vary the framings. \
         `cameraMotion`: a very simple camera move (\"slight push-in\", \"locked shot\"), or null."
            .to_owned(),
    );
    p.push(format!(
        "- Duration: a shot with a line lasts about the number of characters of the line divided \
         by 15, plus 0.6 seconds; a silent shot lasts {} to {} seconds (`silentDurationS`, null \
         when the shot has a line). For a total duration of {} to {} seconds, plan about {} \
         shots (between {} and {} depending on the length of the lines) and check that the sum \
         of the durations falls inside that window.",
        SILENT_SHOT_S.0,
        SILENT_SHOT_S.1,
        target.min_s,
        target.max_s,
        counts.approx,
        counts.min,
        counts.max
    ));
    p.push(format!(
        "- `title`: a short title ({TITLE_MAX} characters at most). `logline`: the episode in one \
         catchy sentence. `summary`: a single sentence ({SUMMARY_MAX} characters at most) that \
         sums up the episode, punchline included; it will be read back to keep the series \
         continuous."
    ));
    p.push(format!(
        "- Publication: a catchy TikTok caption in the language of the series and at most \
         {HASHTAGS_MAX} hashtags, each starting with # and made only of letters, digits and _."
    ));
    p.push(String::new());
    p.push("## Series continuity".to_owned());
    if c.summaries.is_empty() {
        p.push(
            "No previous episode: this is the first episode of the series. Write a \
             self-contained episode that needs nothing but the bible to be understood."
                .to_owned(),
        );
    } else {
        p.push(match c.summaries.len() {
            1 => "Summary of the previous episode:".to_owned(),
            n => format!("Summaries of the last {n} episodes, oldest first:"),
        });
        p.extend(
            c.summaries
                .iter()
                .enumerate()
                .map(|(i, summary)| format!("{}. {summary}", i + 1)),
        );
        p.push(
            "Write a self-contained episode that can be understood without having seen the \
             previous ones. Do not repeat their punchlines or their gags: the running gags of the \
             bible may come back, but with a new twist."
                .to_owned(),
        );
    }
    p.push(String::new());
    p.push(
        "Answer only with a JSON object that matches the provided schema, with no text around it."
            .to_owned(),
    );
    p.join("\n")
}

fn user_en(c: &Context<'_>) -> String {
    let target = c.target();
    let mut p: Vec<String> = vec![format!("Episode idea: {}", c.episode.idea.trim())];
    p.push(String::new());
    let tone = c.episode.tone.trim();
    p.push(if tone.is_empty() {
        "Tone: open, in the spirit of the series bible.".to_owned()
    } else {
        format!("Tone: {tone}")
    });
    p.push(String::new());
    p.push(format!(
        "Target duration: {} to {} seconds, about {} shots.",
        target.min_s, target.max_s, c.counts.approx
    ));
    p.push(String::new());
    p.push("Characters of the episode (use exactly these ids):".to_owned());
    p.extend(
        c.cast
            .iter()
            .map(|ch| entry(PromptLang::En, &ch.name, ch.id, &ch.description)),
    );
    p.push(String::new());
    if c.series.sets.is_empty() {
        p.push("This series has no set: `setId` is always null.".to_owned());
    } else {
        p.push(
            "Sets of the series (use exactly these ids, or null for a shot without a specific \
             set):"
                .to_owned(),
        );
        p.extend(
            c.series
                .sets
                .iter()
                .map(|s| entry(PromptLang::En, &s.name, s.id, &s.description)),
        );
    }
    p.push(String::new());
    p.push("Write the script of the episode.".to_owned());
    p.join("\n")
}

// -------------------------------------------------------------------------------------------------
// Answer
// -------------------------------------------------------------------------------------------------

/// Something to look at in an accepted script (the script is still usable).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all_fields = "camelCase")]
pub enum ScriptWarning {
    /// The line takes more than 10 s to say (FR-012): the shot is too long for the lip-sync;
    /// the user should split it.
    LineTooLong {
        /// The shot.
        shot_id: ShotId,
        /// Its position in the script, from 0.
        shot_index: usize,
        /// The estimated spoken duration, in seconds.
        estimated_duration_s: f32,
    },
    /// A hashtag was dropped: it is not `#` followed by letters, digits or `_`.
    InvalidHashtag {
        /// The hashtag as the model wrote it.
        value: String,
    },
    /// More than 10 valid hashtags: the last ones were dropped.
    TooManyHashtags {
        /// How many were dropped.
        dropped: usize,
    },
    /// A text was longer than its limit and was cut.
    Truncated {
        /// The field (`title`, `summary`, `publication.caption`, `shots[2].visualDescription`).
        field: String,
    },
}

/// The script of the model's answer, as domain values.
#[derive(Debug, Clone, PartialEq)]
pub struct ParsedScript {
    /// Episode title (1–100 characters).
    pub title: String,
    /// The episode in one sentence.
    pub logline: String,
    /// One-sentence summary (≤ 300 characters), the series' continuity memory; the logline when
    /// the model gave none.
    pub summary: String,
    /// The shots, in order, with fresh ids, no take, and `planned_duration_s` estimated from the
    /// line (`Line::estimated_duration_s`) or from `silentDurationS` clamped to 2–6 s.
    pub shots: Vec<Shot>,
    /// Caption and normalized hashtags.
    pub publication: Publication,
    /// What was fixed or should be looked at.
    pub warnings: Vec<ScriptWarning>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawScript {
    title: String,
    #[serde(default)]
    logline: String,
    #[serde(default)]
    summary: String,
    shots: Vec<RawShot>,
    #[serde(default)]
    publication: RawPublication,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawShot {
    visual_description: String,
    framing: Framing,
    #[serde(default)]
    camera_motion: Option<String>,
    #[serde(default)]
    set_id: Option<String>,
    #[serde(default)]
    characters_present: Vec<String>,
    #[serde(default)]
    line: Option<RawLine>,
    #[serde(default)]
    silent_duration_s: Option<f64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawLine {
    speaker_id: String,
    text: String,
    #[serde(default)]
    emotion: String,
    #[serde(default)]
    off_screen: bool,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct RawPublication {
    #[serde(default)]
    caption: String,
    #[serde(default)]
    hashtags: Vec<String>,
}

/// Validates the model's answer against the series and the episode and turns it into domain
/// values.
///
/// Refused (the whole answer): a structure that does not match the schema, a number of shots
/// outside 3–40, an empty title or visual description, an id that is not in the cast of the
/// episode (characters) or in the series (sets), an empty or longer than 400 characters line,
/// and a speaker who is on screen without being in the shot's `charactersPresent`.
///
/// Fixed, with a [`ScriptWarning`]: texts above their limit are cut, invalid or surplus hashtags
/// are dropped. A line that takes more than 10 s to say is kept and flagged
/// ([`ScriptWarning::LineTooLong`]) so that the user can split it (FR-012).
///
/// # Errors
/// A [`PromptError`] locating the first problem found.
pub fn parse_script_output(
    json: &Value,
    series: &Series,
    episode: &Episode,
) -> Result<ParsedScript, PromptError> {
    let raw = RawScript::deserialize(json).map_err(|e| PromptError::MalformedOutput {
        reason: e.to_string(),
    })?;
    let mut warnings = Vec::new();

    let title = text_field("title", &raw.title, TITLE_MAX, &mut warnings);
    if title.is_empty() {
        return Err(invalid("title", "must not be empty"));
    }
    let logline = raw.logline.trim().to_owned();
    let summary_source = if raw.summary.trim().is_empty() {
        &logline
    } else {
        &raw.summary
    };
    let summary = text_field("summary", summary_source, SUMMARY_MAX, &mut warnings);

    if !SHOTS_RANGE.contains(&raw.shots.len()) {
        return Err(invalid(
            "shots",
            &format!(
                "expected {} to {} shots, got {}",
                SHOTS_RANGE.start(),
                SHOTS_RANGE.end(),
                raw.shots.len()
            ),
        ));
    }
    let shots = raw
        .shots
        .iter()
        .enumerate()
        .map(|(index, shot)| parse_shot(index, shot, series, episode, &mut warnings))
        .collect::<Result<Vec<_>, _>>()?;

    let publication = Publication {
        caption: text_field(
            "publication.caption",
            &raw.publication.caption,
            CAPTION_MAX,
            &mut warnings,
        ),
        hashtags: normalize_hashtags(&raw.publication.hashtags, &mut warnings),
        ai_label_reminder: true,
    };
    Ok(ParsedScript {
        title,
        logline,
        summary,
        shots,
        publication,
        warnings,
    })
}

fn invalid(at: &str, reason: &str) -> PromptError {
    PromptError::InvalidField {
        at: at.to_owned(),
        reason: reason.to_owned(),
    }
}

/// `text` trimmed and cut to `max` characters (with a warning when it was cut).
fn text_field(field: &str, text: &str, max: usize, warnings: &mut Vec<ScriptWarning>) -> String {
    let (cut, was_cut) = truncate_chars(text.trim(), max);
    if was_cut {
        warnings.push(ScriptWarning::Truncated {
            field: field.to_owned(),
        });
    }
    cut.trim_end().to_owned()
}

fn parse_shot(
    index: usize,
    raw: &RawShot,
    series: &Series,
    episode: &Episode,
    warnings: &mut Vec<ScriptWarning>,
) -> Result<Shot, PromptError> {
    let at = |field: &str| format!("shots[{index}].{field}");

    let visual = text_field(
        &at("visualDescription"),
        &raw.visual_description,
        VISUAL_DESCRIPTION_MAX,
        warnings,
    );
    if visual.is_empty() {
        return Err(invalid(&at("visualDescription"), "must not be empty"));
    }
    let mut shot = Shot::new(visual, raw.framing);
    shot.camera_motion = raw
        .camera_motion
        .as_deref()
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .map(str::to_owned);

    if let Some(id) = &raw.set_id {
        let set = SetId::from_str(id)
            .ok()
            .filter(|set| series.set(*set).is_some())
            .ok_or_else(|| PromptError::UnknownSet {
                at: at("setId"),
                id: id.clone(),
            })?;
        shot.set_id = Some(set);
    }

    for (i, id) in raw.characters_present.iter().enumerate() {
        let character = cast_member(id, episode, || format!("{}[{i}]", at("charactersPresent")))?;
        if !shot.characters_present.contains(&character) {
            shot.characters_present.push(character);
        }
    }

    shot.planned_duration_s = match &raw.line {
        Some(raw_line) => {
            let line = parse_line(index, raw_line, &shot, episode)?;
            let estimated = line.estimated_duration_s();
            if estimated > MAX_LINE_DURATION_S + DURATION_EPSILON_S {
                warnings.push(ScriptWarning::LineTooLong {
                    shot_id: shot.id,
                    shot_index: index,
                    estimated_duration_s: estimated,
                });
            }
            shot.line = Some(line);
            estimated
        }
        None => raw
            .silent_duration_s
            .map_or(Shot::DEFAULT_SILENT_DURATION_S, |s| {
                (s as f32).clamp(SILENT_SHOT_S.0, SILENT_SHOT_S.1)
            }),
    };
    Ok(shot)
}

fn parse_line(
    index: usize,
    raw: &RawLine,
    shot: &Shot,
    episode: &Episode,
) -> Result<Line, PromptError> {
    let at = |field: &str| format!("shots[{index}].line.{field}");
    let speaker = cast_member(&raw.speaker_id, episode, || at("speakerId"))?;
    let text = raw.text.trim();
    let length = text.chars().count();
    if length == 0 {
        return Err(invalid(&at("text"), "must not be empty"));
    }
    if length > LINE_TEXT_MAX {
        return Err(invalid(
            &at("text"),
            &format!("{length} characters, at most {LINE_TEXT_MAX} allowed"),
        ));
    }
    if !raw.off_screen && !shot.characters_present.contains(&speaker) {
        return Err(PromptError::SpeakerNotPresent {
            at: at("speakerId"),
        });
    }
    let mut line = Line::new(speaker, text, raw.emotion.trim());
    line.off_screen = raw.off_screen;
    Ok(line)
}

/// The cast member whose id is `id`; the schema only allows cast ids, so anything else (an id
/// of another character of the series, or garbage) is unknown.
fn cast_member(
    id: &str,
    episode: &Episode,
    at: impl FnOnce() -> String,
) -> Result<CharacterId, PromptError> {
    CharacterId::from_str(id)
        .ok()
        .filter(|character| episode.cast.contains(character))
        .ok_or_else(|| PromptError::UnknownCharacter {
            at: at(),
            id: id.to_owned(),
        })
}

/// Hashtags as `#` + letters, digits or `_` (`^#[\p{L}\p{N}_]+$`): a missing or doubled `#` is
/// fixed, anything else invalid is dropped with a warning, duplicates (ignoring case) are dropped
/// silently, and at most 10 are kept.
fn normalize_hashtags(raw: &[String], warnings: &mut Vec<ScriptWarning>) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut tags = Vec::new();
    for tag in raw {
        let body = tag.trim().trim_start_matches('#');
        if body.is_empty() || !body.chars().all(|c| c.is_alphanumeric() || c == '_') {
            warnings.push(ScriptWarning::InvalidHashtag {
                value: tag.trim().to_owned(),
            });
        } else if seen.insert(body.to_lowercase()) {
            tags.push(format!("#{body}"));
        }
    }
    if tags.len() > HASHTAGS_MAX {
        warnings.push(ScriptWarning::TooManyHashtags {
            dropped: tags.len() - HASHTAGS_MAX,
        });
        tags.truncate(HASHTAGS_MAX);
    }
    tags
}

#[cfg(test)]
mod tests {
    use super::*;

    fn counts(min_s: u16, max_s: u16) -> (usize, usize, usize) {
        let c = shot_counts(TargetDuration { min_s, max_s });
        (c.approx, c.min, c.max)
    }

    #[test]
    fn shot_counts_follow_the_window() {
        assert_eq!(counts(60, 90), (17, 10, 30));
        assert_eq!(counts(30, 45), (8, 5, 15));
    }

    #[test]
    fn shot_counts_stay_within_the_schema_bounds() {
        let (approx, min, max) = counts(10, 10);
        assert!(
            (3..=40).contains(&min) && (min..=max).contains(&approx),
            "{min} {approx} {max}"
        );
        let (approx, min, max) = counts(180, 180);
        assert_eq!(max, 40);
        assert!((min..=max).contains(&approx), "{min} {approx} {max}");
        for min_s in (10..=180).step_by(7) {
            for max_s in (min_s..=180).step_by(11) {
                let (approx, min, max) = counts(min_s, max_s);
                assert!(
                    3 <= min && min <= approx && approx <= max && max <= 40,
                    "{min_s}-{max_s}: {min} {approx} {max}"
                );
            }
        }
    }

    #[test]
    fn the_embedded_schema_is_the_contract() {
        let schema: Value = serde_json::from_str(SCHEMA_TEMPLATE).unwrap();
        assert_eq!(schema["$id"], "toon-creator/script-output/v1");
        let text = schema.to_string();
        assert!(text.contains(CAST_PLACEHOLDER) && text.contains(SET_PLACEHOLDER));
    }

    #[test]
    fn instantiation_replaces_every_placeholder() {
        let schema = instantiate_schema(&["c1".to_owned(), "c2".to_owned()], &["s1".to_owned()]);
        let text = schema.to_string();
        assert!(
            !text.contains(CAST_PLACEHOLDER) && !text.contains(SET_PLACEHOLDER),
            "{text}"
        );
        assert!(text.contains("\"c2\"") && text.contains("\"s1\""));
    }

    #[test]
    fn hashtags_keep_unicode_letters_and_digits() {
        let mut warnings = Vec::new();
        let tags = normalize_hashtags(
            &["#été".to_owned(), "漢字".to_owned(), "#a-b".to_owned()],
            &mut warnings,
        );
        assert_eq!(tags, ["#été", "#漢字"]);
        assert_eq!(warnings.len(), 1);
    }
}
