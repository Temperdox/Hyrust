//! Dense integer identifiers.
//!
//! Files and tags get small sequential ids so they can live in roaring
//! bitmaps and fixed-width keys. Services are few, so a `u16` is plenty.

use std::fmt;

use serde::{Deserialize, Serialize};

macro_rules! id_type {
    ($name:ident, $repr:ty, $repr_name:literal, $doc:literal) => {
        #[doc = $doc]
        #[derive(
            Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Serialize, Deserialize,
        )]
        #[serde(transparent)]
        #[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(as = $repr_name))]
        pub struct $name(pub $repr);

        impl $name {
            pub const fn new(raw: $repr) -> Self {
                Self(raw)
            }

            pub const fn raw(self) -> $repr {
                self.0
            }
        }

        impl From<$repr> for $name {
            fn from(raw: $repr) -> Self {
                Self(raw)
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "{}", self.0)
            }
        }
    };
}

id_type!(
    FileId,
    u32,
    "u32",
    "Dense id of a file known to the store. Starts at 1."
);
id_type!(
    TagId,
    u32,
    "u32",
    "Dense id of an interned tag string. Starts at 1."
);
id_type!(
    ServiceId,
    u16,
    "u16",
    "Id of a file or tag service (domain). Starts at 1."
);
