use std::borrow::Cow;
use std::sync::Arc;

use fluent_bundle::{FluentArgs, FluentValue};

/// A message argument.
#[derive(Clone, Debug, PartialEq)]
pub enum Arg {
    Str(Arc<str>),
    Num(f64),
}

impl Arg {
    #[doc(hidden)]
    pub fn to_value(&self) -> FluentValue<'static> {
        match self {
            Arg::Str(s) => FluentValue::from(s.to_string()),
            Arg::Num(n) => FluentValue::from(*n),
        }
    }
}

impl Arg {
    /// The Fluent value borrowing this argument: formatting copies no string.
    pub fn as_value(&self) -> FluentValue<'_> {
        match self {
            Arg::Str(s) => FluentValue::String(Cow::Borrowed(s)),
            Arg::Num(n) => FluentValue::from(*n),
        }
    }
}

/// What `t!` accepts as an argument value: everything [`Arg`] is built from,
/// turned into a Fluent value without going through an `Arg`, so a borrowed
/// string stays borrowed.
#[doc(hidden)]
pub trait ArgValue<'a> {
    fn into_value(self) -> FluentValue<'a>;
}

impl<'a> ArgValue<'a> for &'a str {
    fn into_value(self) -> FluentValue<'a> {
        FluentValue::String(Cow::Borrowed(self))
    }
}
impl<'a> ArgValue<'a> for &'a String {
    fn into_value(self) -> FluentValue<'a> {
        FluentValue::String(Cow::Borrowed(self))
    }
}
impl<'a> ArgValue<'a> for String {
    fn into_value(self) -> FluentValue<'a> {
        FluentValue::String(Cow::Owned(self))
    }
}
impl<'a> ArgValue<'a> for Arc<str> {
    fn into_value(self) -> FluentValue<'a> {
        FluentValue::String(Cow::Owned(self.as_ref().to_owned()))
    }
}
impl<'a> ArgValue<'a> for Arg {
    fn into_value(self) -> FluentValue<'a> {
        self.to_value()
    }
}
impl<'a> ArgValue<'a> for f64 {
    fn into_value(self) -> FluentValue<'a> {
        FluentValue::from(self)
    }
}
macro_rules! num_value {
    ($($t:ty),*) => {$(impl<'a> ArgValue<'a> for $t {
        fn into_value(self) -> FluentValue<'a> { FluentValue::from(self as f64) }
    })*};
}
num_value!(i8, i16, i32, i64, isize, u8, u16, u32, u64, usize, f32);

/// The arguments of one `t!` call, built in a single expression so borrowed
/// values live until the message is formatted.
#[doc(hidden)]
pub fn args<'a, const N: usize>(pairs: [(&'static str, FluentValue<'a>); N]) -> FluentArgs<'a> {
    let mut args = FluentArgs::with_capacity(N);
    for (name, value) in pairs {
        args.set(name, value);
    }
    args
}

impl From<&str> for Arg {
    fn from(s: &str) -> Self {
        Arg::Str(s.into())
    }
}
impl From<String> for Arg {
    fn from(s: String) -> Self {
        Arg::Str(s.into())
    }
}
impl From<&String> for Arg {
    fn from(s: &String) -> Self {
        Arg::Str(s.as_str().into())
    }
}
impl From<Arc<str>> for Arg {
    fn from(s: Arc<str>) -> Self {
        Arg::Str(s)
    }
}
impl From<f64> for Arg {
    fn from(n: f64) -> Self {
        Arg::Num(n)
    }
}
macro_rules! num_from {
    ($($t:ty),*) => {$(impl From<$t> for Arg { fn from(n: $t) -> Self { Arg::Num(n as f64) } })*};
}
num_from!(i8, i16, i32, i64, isize, u8, u16, u32, u64, usize, f32);

/// Text produced in one crate and rendered in another (provider errors,
/// notices): a message id in a namespace plus its arguments.
#[derive(Clone, Debug, PartialEq)]
pub struct LocalizedText {
    pub ns: Arc<str>,
    pub id: Arc<str>,
    pub args: Vec<(Arc<str>, Arg)>,
}

impl LocalizedText {
    pub fn new(ns: &str, id: &str) -> Self {
        Self {
            ns: ns.into(),
            id: id.into(),
            args: Vec::new(),
        }
    }

    pub fn with(mut self, name: &str, value: impl Into<Arg>) -> Self {
        self.args.push((name.into(), value.into()));
        self
    }
}
