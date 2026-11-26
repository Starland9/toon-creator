//! Identifiers: UUID v7 newtypes (sortable by creation date), one type per entity so that a
//! `ShotId` can never be passed where a `TakeId` is expected.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

macro_rules! define_id {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        #[derive(
            Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize,
        )]
        #[cfg_attr(feature = "specta", derive(specta::Type))]
        #[serde(transparent)]
        pub struct $name(Uuid);

        impl $name {
            /// Generates a fresh UUID v7 (time-ordered) identifier.
            #[must_use]
            pub fn new() -> Self {
                Self(Uuid::now_v7())
            }

            /// Wraps an existing UUID (any version; files written by hand are accepted).
            #[must_use]
            pub const fn from_uuid(uuid: Uuid) -> Self {
                Self(uuid)
            }

            /// The underlying UUID.
            #[must_use]
            pub const fn as_uuid(&self) -> &Uuid {
                &self.0
            }

            /// The last 8 hex characters, used in folder names (`<slug>-<id8>`).
            ///
            /// The *last* ones: a UUID v7 starts with a millisecond timestamp, so its first 8
            /// characters only change every ~65 s and two items created close together would
            /// get the same folder. The tail is random.
            #[must_use]
            pub fn short(&self) -> String {
                let simple = self.0.simple().to_string();
                simple[simple.len() - 8..].to_owned()
            }
        }

        impl Default for $name {
            fn default() -> Self {
                Self::new()
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                fmt::Display::fmt(&self.0.hyphenated(), f)
            }
        }

        impl FromStr for $name {
            type Err = uuid::Error;

            fn from_str(s: &str) -> Result<Self, Self::Err> {
                Uuid::parse_str(s).map(Self)
            }
        }

        impl From<Uuid> for $name {
            fn from(uuid: Uuid) -> Self {
                Self(uuid)
            }
        }
    };
}

define_id!(
    /// Identifier of a series (`series.json`).
    SeriesId
);
define_id!(
    /// Identifier of a recurring character.
    CharacterId
);
define_id!(
    /// Identifier of a recurring set (decor).
    SetId
);
define_id!(
    /// Identifier of an episode (`episode.json`).
    EpisodeId
);
define_id!(
    /// Identifier of a shot; stable when shots are reordered.
    ShotId
);
define_id!(
    /// Identifier of a take (one generated or imported version of an element of a shot).
    TakeId
);
define_id!(
    /// Identifier of a generation job (SQLite `jobs` table).
    JobId
);
define_id!(
    /// Identifier of a sound-effect cue placed on a shot.
    SfxCueId
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_ids_are_v7_unique_and_time_ordered() {
        let ids: Vec<SeriesId> = (0..200).map(|_| SeriesId::new()).collect();
        assert!(ids.iter().all(|id| id.as_uuid().get_version_num() == 7));
        assert!(
            ids.windows(2).all(|w| w[0] < w[1]),
            "v7 ids must sort by creation"
        );
    }

    #[test]
    fn serializes_as_plain_hyphenated_string() {
        let id: ShotId = "0193b2c4-0000-7000-8000-0000000000a1".parse().unwrap();
        assert_eq!(
            serde_json::to_string(&id).unwrap(),
            "\"0193b2c4-0000-7000-8000-0000000000a1\""
        );
        let back: ShotId =
            serde_json::from_str("\"0193b2c4-0000-7000-8000-0000000000a1\"").unwrap();
        assert_eq!(back, id);
        assert_eq!(id.to_string(), "0193b2c4-0000-7000-8000-0000000000a1");
    }

    #[test]
    fn rejects_garbage() {
        assert!("not-a-uuid".parse::<TakeId>().is_err());
        assert!(serde_json::from_str::<TakeId>("\"nope\"").is_err());
        assert!(serde_json::from_str::<TakeId>("12").is_err());
    }

    #[test]
    fn short_is_the_last_eight_characters() {
        let id: SeriesId = "0193b2c4-7d1e-7c3a-9f00-1a2b3c4d5e6f".parse().unwrap();
        assert_eq!(id.short(), "3c4d5e6f");
    }

    #[test]
    fn ids_created_in_the_same_millisecond_window_have_different_short_forms() {
        let shorts: std::collections::BTreeSet<String> =
            (0..1000).map(|_| EpisodeId::new().short()).collect();
        // The random tail makes collisions among 1000 ids practically impossible.
        assert!(
            shorts.len() >= 999,
            "only {} distinct short ids",
            shorts.len()
        );
    }

    #[test]
    fn id_types_are_distinct_map_keys() {
        use std::collections::BTreeMap;
        let id = ShotId::new();
        let mut map = BTreeMap::new();
        map.insert(id, "x".to_string());
        let json = serde_json::to_string(&map).unwrap();
        let back: BTreeMap<ShotId, String> = serde_json::from_str(&json).unwrap();
        assert_eq!(back[&id], "x");
    }
}
