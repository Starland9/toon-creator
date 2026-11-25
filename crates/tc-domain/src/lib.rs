//! Pure domain types of Toon Creator, with no I/O and no dependency on any provider.
//!
//! Holds the identifiers (UUID v7 newtypes), money (`UsdMicros`), series, characters, sets,
//! branding, episodes, shots, lines and takes, and the `EpisodeStage` state machine, together
//! with their validation rules. Everything here is serializable (camelCase JSON) and testable
//! without a GUI, a network or a database.

pub mod common;
pub mod edit;
pub mod episode;
pub mod ids;
pub mod money;
pub mod series;
pub mod settings;
pub mod stage;
pub mod take;
pub mod validation;

pub use common::*;
pub use edit::*;
pub use episode::*;
pub use ids::*;
pub use money::UsdMicros;
pub use series::*;
pub use settings::*;
pub use stage::*;
pub use take::*;
pub use validation::{ValidationError, ValidationResult};
