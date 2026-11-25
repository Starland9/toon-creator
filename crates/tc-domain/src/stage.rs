//! The episode state machine (data-model.md §5 « EpisodeStage »).
//!
//! ```text
//! Idea ──GenerateScript──▶ Idea           (a script job is queued; the stage is unchanged)
//! Idea / ScriptDraft ──ScriptReady──▶ ScriptDraft   (the script job finished, result stored)
//! ScriptDraft ──ValidateScript──▶ ScriptValidated
//! ScriptValidated ──ValidateStoryboard──▶ StoryboardValidated   (cost confirmation, pause 2)
//! StoryboardValidated ──AllVideosReady──▶ Assembly
//! Assembly / Exported ──Export──▶ Exported            (re-export allowed)
//! ScriptValidated.. ──UnlockScript──▶ ScriptDraft      (dependents become stale, FR-020)
//! ```
//!
//! `GenerateScript` is the *request* (allowed only while the script is editable, i.e. `Idea` or
//! `ScriptDraft`, which also allows regenerating a draft); `ScriptReady` is the *completion* of the
//! script job and is what actually moves `Idea` to `ScriptDraft`.

use serde::{Deserialize, Serialize};

use crate::common::Capability;

/// Where an episode is in the production pipeline. Ordered: `Idea < ScriptDraft < …`, so that
/// « stage ≥ ScriptValidated » is a plain comparison. Serialized as the variant name.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default, Serialize, Deserialize,
)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum EpisodeStage {
    /// Only an idea; no script yet.
    #[default]
    Idea,
    /// Script generated, editable.
    ScriptDraft,
    /// Script locked; voices and key images may be generated.
    ScriptValidated,
    /// Storyboard (voices + key images) approved and video cost confirmed; videos and lip-sync
    /// may be generated.
    StoryboardValidated,
    /// Every shot has its final video; editing and export are available.
    Assembly,
    /// Exported at least once.
    Exported,
}

impl EpisodeStage {
    /// Every stage, in order.
    pub const ALL: [Self; 6] = [
        Self::Idea,
        Self::ScriptDraft,
        Self::ScriptValidated,
        Self::StoryboardValidated,
        Self::Assembly,
        Self::Exported,
    ];

    /// The stage reached by `action`, or [`StageError::InvalidTransition`].
    pub fn transition(self, action: StageAction) -> Result<Self, StageError> {
        use EpisodeStage::{
            Assembly, Exported, Idea, ScriptDraft, ScriptValidated, StoryboardValidated,
        };
        use StageAction::{
            AllVideosReady, Export, GenerateScript, ScriptReady, UnlockScript, ValidateScript,
            ValidateStoryboard,
        };
        let next = match (self, action) {
            (Idea, GenerateScript) => Idea,
            (ScriptDraft, GenerateScript) => ScriptDraft,
            (Idea | ScriptDraft, ScriptReady) => ScriptDraft,
            (ScriptDraft, ValidateScript) => ScriptValidated,
            (ScriptValidated | StoryboardValidated | Assembly | Exported, UnlockScript) => {
                ScriptDraft
            }
            (ScriptValidated, ValidateStoryboard) => StoryboardValidated,
            (StoryboardValidated, AllVideosReady) => Assembly,
            (Assembly | Exported, Export) => Exported,
            (from, action) => return Err(StageError::InvalidTransition { from, action }),
        };
        Ok(next)
    }

    /// Whether `action` is allowed now.
    #[must_use]
    pub fn can(self, action: StageAction) -> bool {
        self.transition(action).is_ok()
    }

    /// Whether a generation of this capability may be started at this stage:
    ///
    /// * `Text`: only while the script is editable (`Idea`, `ScriptDraft`);
    /// * `Voice`, `Image`: from `ScriptValidated`;
    /// * `Video`, `LipSync`: from `StoryboardValidated`;
    /// * `Music`, `Sfx`: from `ScriptValidated` (the shot list is then stable; the data model
    ///   does not restrict them, this is the earliest point where they make sense).
    #[must_use]
    pub fn allows(self, capability: Capability) -> bool {
        match capability {
            Capability::Text => self < Self::ScriptValidated,
            Capability::Voice | Capability::Image | Capability::Music | Capability::Sfx => {
                self >= Self::ScriptValidated
            }
            Capability::Video | Capability::LipSync => self >= Self::StoryboardValidated,
        }
    }
}

/// Something that can happen to an episode and move it between stages.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum StageAction {
    /// The user asked for the script to be (re)generated.
    GenerateScript,
    /// The script job finished and its result was stored.
    ScriptReady,
    /// The user validated the script (pause 1).
    ValidateScript,
    /// The user reopened the script for editing.
    UnlockScript,
    /// The user validated the storyboard and confirmed the video cost (pause 2).
    ValidateStoryboard,
    /// Every shot now has its final active video.
    AllVideosReady,
    /// The episode was exported.
    Export,
}

impl StageAction {
    /// Every action.
    pub const ALL: [Self; 7] = [
        Self::GenerateScript,
        Self::ScriptReady,
        Self::ValidateScript,
        Self::UnlockScript,
        Self::ValidateStoryboard,
        Self::AllVideosReady,
        Self::Export,
    ];
}

/// A refused stage change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum StageError {
    /// `action` is not possible from stage `from`.
    #[error("action {action:?} is not allowed in stage {from:?}")]
    InvalidTransition {
        /// Current stage.
        from: EpisodeStage,
        /// Refused action.
        action: StageAction,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    use EpisodeStage::*;
    use StageAction::*;

    const ALLOWED: &[(EpisodeStage, StageAction, EpisodeStage)] = &[
        (Idea, GenerateScript, Idea),
        (ScriptDraft, GenerateScript, ScriptDraft),
        (Idea, ScriptReady, ScriptDraft),
        (ScriptDraft, ScriptReady, ScriptDraft),
        (ScriptDraft, ValidateScript, ScriptValidated),
        (ScriptValidated, UnlockScript, ScriptDraft),
        (StoryboardValidated, UnlockScript, ScriptDraft),
        (Assembly, UnlockScript, ScriptDraft),
        (Exported, UnlockScript, ScriptDraft),
        (ScriptValidated, ValidateStoryboard, StoryboardValidated),
        (StoryboardValidated, AllVideosReady, Assembly),
        (Assembly, Export, Exported),
        (Exported, Export, Exported),
    ];

    #[test]
    fn every_stage_action_pair_is_either_allowed_or_rejected() {
        let mut allowed = 0;
        let mut rejected = 0;
        for stage in EpisodeStage::ALL {
            for action in StageAction::ALL {
                let expected = ALLOWED
                    .iter()
                    .find(|(s, a, _)| *s == stage && *a == action)
                    .map(|(_, _, next)| *next);
                match (stage.transition(action), expected) {
                    (Ok(next), Some(want)) => {
                        assert_eq!(next, want, "{stage:?} --{action:?}-->");
                        assert!(stage.can(action));
                        allowed += 1;
                    }
                    (Err(err), None) => {
                        assert_eq!(
                            err,
                            StageError::InvalidTransition {
                                from: stage,
                                action
                            }
                        );
                        assert!(!stage.can(action));
                        rejected += 1;
                    }
                    (got, want) => panic!("{stage:?} --{action:?}--> got {got:?}, want {want:?}"),
                }
            }
        }
        assert_eq!(allowed, ALLOWED.len());
        assert_eq!(allowed + rejected, 6 * 7);
    }

    #[test]
    fn happy_path_walks_the_whole_pipeline() {
        let mut stage = Idea;
        for (action, expected) in [
            (GenerateScript, Idea),
            (ScriptReady, ScriptDraft),
            (ValidateScript, ScriptValidated),
            (ValidateStoryboard, StoryboardValidated),
            (AllVideosReady, Assembly),
            (Export, Exported),
            (Export, Exported),
        ] {
            stage = stage.transition(action).unwrap();
            assert_eq!(stage, expected);
        }
    }

    #[test]
    fn unlocking_sends_back_to_draft_and_the_script_can_be_validated_again() {
        let stage = StoryboardValidated.transition(UnlockScript).unwrap();
        assert_eq!(stage, ScriptDraft);
        assert_eq!(stage.transition(ValidateScript).unwrap(), ScriptValidated);
    }

    #[test]
    fn skipping_a_stage_is_refused() {
        assert!(Idea.transition(ValidateScript).is_err());
        assert!(ScriptDraft.transition(ValidateStoryboard).is_err());
        assert!(ScriptValidated.transition(AllVideosReady).is_err());
        assert!(ScriptValidated.transition(Export).is_err());
        assert!(Idea.transition(UnlockScript).is_err());
        assert!(ScriptDraft.transition(UnlockScript).is_err());
    }

    #[test]
    fn stages_are_ordered() {
        assert!(Idea < ScriptDraft);
        assert!(ScriptDraft < ScriptValidated);
        assert!(ScriptValidated < StoryboardValidated);
        assert!(StoryboardValidated < Assembly);
        assert!(Assembly < Exported);
    }

    #[test]
    fn generation_rules_per_capability() {
        use Capability::*;
        let expect = |cap: Capability, allowed_in: &[EpisodeStage]| {
            for stage in EpisodeStage::ALL {
                assert_eq!(
                    stage.allows(cap),
                    allowed_in.contains(&stage),
                    "{stage:?} allows {cap:?}"
                );
            }
        };
        expect(Text, &[Idea, ScriptDraft]);
        let from_script_validated = [ScriptValidated, StoryboardValidated, Assembly, Exported];
        expect(Voice, &from_script_validated);
        expect(Image, &from_script_validated);
        expect(Music, &from_script_validated);
        expect(Sfx, &from_script_validated);
        let from_storyboard_validated = [StoryboardValidated, Assembly, Exported];
        expect(Video, &from_storyboard_validated);
        expect(LipSync, &from_storyboard_validated);
    }

    #[test]
    fn serializes_as_variant_names() {
        assert_eq!(
            serde_json::to_string(&ScriptDraft).unwrap(),
            "\"ScriptDraft\""
        );
        assert_eq!(
            serde_json::to_string(&StoryboardValidated).unwrap(),
            "\"StoryboardValidated\""
        );
        assert_eq!(
            serde_json::to_string(&ValidateStoryboard).unwrap(),
            "\"ValidateStoryboard\""
        );
        for stage in EpisodeStage::ALL {
            let json = serde_json::to_string(&stage).unwrap();
            assert_eq!(serde_json::from_str::<EpisodeStage>(&json).unwrap(), stage);
        }
    }

    #[test]
    fn error_message_names_stage_and_action() {
        let err = Idea.transition(Export).unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("Export") && msg.contains("Idea"), "{msg}");
    }
}
