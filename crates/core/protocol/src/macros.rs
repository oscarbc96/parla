/// A string enum with an `Other(String)` fallback so unknown values round-trip.
macro_rules! string_enum {
    ($(#[$m:meta])* $name:ident { $($(#[$vm:meta])* $variant:ident = $s:literal),+ $(,)? }) => {
        $(#[$m])*
        #[derive(Clone, Debug, PartialEq, Eq, Hash)]
        pub enum $name { $($(#[$vm])* $variant,)+ Other(String) }

        impl $name {
            pub fn as_str(&self) -> &str {
                match self { $(Self::$variant => $s,)+ Self::Other(s) => s }
            }
        }
        impl From<&str> for $name {
            fn from(s: &str) -> Self {
                match s { $($s => Self::$variant,)+ other => Self::Other(other.to_owned()) }
            }
        }
        impl serde::Serialize for $name {
            fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                s.serialize_str(self.as_str())
            }
        }
        impl<'de> serde::Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                let s = <String as serde::Deserialize>::deserialize(d)?;
                Ok(Self::from(s.as_str()))
            }
        }
    };
}

/// An internally tagged enum (`"type"`) with an `Unknown(Value)` catch-all.
/// Unknown types, and known types whose payload does not fit, are kept as raw
/// JSON and serialised back unchanged. Every variant is a struct variant
/// (`{}` for none).
macro_rules! open_enum {
    ($(#[$em:meta])* $name:ident / $known:ident {
        $($(#[$vm:meta])* $variant:ident { $($(#[$fm:meta])* $field:ident : $ty:ty),* $(,)? } = $tag:literal),+ $(,)?
    }) => {
        $(#[$em])*
        #[derive(Clone, Debug, PartialEq)]
        pub enum $name {
            $($(#[$vm])* $variant { $($field: $ty),* },)+
            /// A type this version does not know, as received.
            Unknown(serde_json::Value),
        }

        #[derive(serde::Serialize, serde::Deserialize)]
        #[serde(tag = "type")]
        enum $known {
            $(#[serde(rename = $tag)] $variant { $($(#[$fm])* $field: $ty),* },)+
        }

        impl From<$known> for $name {
            fn from(k: $known) -> Self {
                match k { $($known::$variant { $($field),* } => $name::$variant { $($field),* },)+ }
            }
        }

        impl serde::Serialize for $name {
            fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                match self {
                    $name::Unknown(v) => serde::Serialize::serialize(v, s),
                    $($name::$variant { $($field),* } => {
                        serde::Serialize::serialize(&$known::$variant { $($field: $field.clone()),* }, s)
                    })+
                }
            }
        }

        impl<'de> serde::Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                let v = <serde_json::Value as serde::Deserialize>::deserialize(d)?;
                match <$known as serde::Deserialize>::deserialize(&v) {
                    Ok(k) => Ok(k.into()),
                    Err(_) => Ok($name::Unknown(v)),
                }
            }
        }
    };
}
