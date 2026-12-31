//! Whether an event of a stream brings any of the model's own words, for the
//! time to the first token.

use std::fmt;

use serde::{
    Deserialize, Deserializer,
    de::{IgnoredAny, MapAccess, SeqAccess, Visitor},
};

/// Whether a JSON value has any text of the model in it: of its answer, of its
/// thinking, or of a tool call. Streams begin with empty ones. Every field
/// counts but the few in [`Field`], since services with the same API add
/// their own, such as `reasoning_content`. Allocates nothing.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Output(pub(super) bool);

impl<'de> Deserialize<'de> for Output {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(OutputVisitor)
    }
}

/// The name of a field. All but `Other` hold text that isn't the model's.
#[derive(Deserialize)]
#[serde(field_identifier, rename_all = "snake_case")]
enum Field {
    Id,
    Role,
    Signature,
    Type,
    #[serde(other)]
    Other,
}

struct OutputVisitor;

impl<'de> Visitor<'de> for OutputVisitor {
    type Value = Output;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("any value")
    }

    fn visit_str<E>(self, text: &str) -> Result<Output, E> {
        Ok(Output(!text.is_empty()))
    }

    fn visit_u64<E>(self, _: u64) -> Result<Output, E> {
        Ok(Output(false))
    }

    fn visit_i64<E>(self, _: i64) -> Result<Output, E> {
        Ok(Output(false))
    }

    fn visit_f64<E>(self, _: f64) -> Result<Output, E> {
        Ok(Output(false))
    }

    fn visit_bool<E>(self, _: bool) -> Result<Output, E> {
        Ok(Output(false))
    }

    fn visit_unit<E>(self) -> Result<Output, E> {
        Ok(Output(false))
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Output, A::Error> {
        let mut any = false;
        while let Some(Output(more)) = seq.next_element()? {
            any |= more;
        }
        Ok(Output(any))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Output, A::Error> {
        let mut any = false;
        while let Some(field) = map.next_key()? {
            if matches!(field, Field::Other) {
                any |= map.next_value::<Output>()?.0;
            } else {
                map.next_value::<IgnoredAny>()?;
            }
        }
        Ok(Output(any))
    }
}
