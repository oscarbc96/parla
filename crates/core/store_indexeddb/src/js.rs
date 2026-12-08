//! Keys and rows as JavaScript values: the field names, the key builders and
//! typed access to a stored row.

use js_sys::{Array, Object, Reflect, Uint8Array};
use settings::WorkspaceKey;
use store::StoreError;
use wasm_bindgen::{JsCast, JsValue};
use web_sys::IdbKeyRange;

/// The inline key path of every store.
pub const F_KEY: &str = "k";
/// Index fields of `messages` (a row without the field is not in the index).
pub const F_SHOWN: &str = "sh";
pub const F_THREAD: &str = "th";
pub const F_FILES: &str = "fl";
pub const F_FILE_ID: &str = "fid";
pub const F_RECENT: &str = "wt";
/// The token entries of a row (`[p, w, token, ts_key, ts, conversation]` each,
/// in the multi-entry `tokens` index).
pub const F_TOKENS: &str = "tok";
/// Set (to the row's `recent` key) on a row that is not in the token index.
pub const F_UNINDEXED: &str = "ux";
/// The ordering key of the stores that read in a non-key order.
pub const F_ORDER: &str = "o";

pub const IX_SHOWN: &str = "shown";
pub const IX_THREAD: &str = "thread";
pub const IX_FILES: &str = "files";
pub const IX_FILE_ID: &str = "file_id";
pub const IX_RECENT: &str = "recent";
pub const IX_TOKENS: &str = "tokens";
pub const IX_UNINDEXED: &str = "unindexed";
pub const IX_CREATED: &str = "created";
pub const IX_DUE: &str = "due";
pub const IX_USED: &str = "used";

pub fn s(v: &str) -> JsValue {
    JsValue::from_str(v)
}

pub fn n(v: f64) -> JsValue {
    JsValue::from_f64(v)
}

pub fn i(v: i64) -> JsValue {
    JsValue::from_f64(v as f64)
}

/// An array key or value from its parts.
pub fn arr(parts: impl IntoIterator<Item = JsValue>) -> Array {
    parts.into_iter().collect()
}

/// `[provider, workspace, rest...]`.
pub fn key(ws: &WorkspaceKey, rest: impl IntoIterator<Item = JsValue>) -> Array {
    arr([s(&ws.provider.0), s(&ws.id.0)].into_iter().chain(rest))
}

/// Every key that starts with `[provider, workspace, rest...]`.
pub fn prefix(
    ws: &WorkspaceKey,
    rest: impl IntoIterator<Item = JsValue>,
) -> Result<IdbKeyRange, StoreError> {
    let lower = key(ws, rest);
    // A copy: cloning the handle would share (and extend) the lower bound.
    let upper = lower.slice(0, lower.length());
    // An empty array sorts after every string and number, so it ends the prefix.
    upper.push(&Array::new());
    IdbKeyRange::bound(&lower, &upper).map_err(|e| crate::idb::map_js_error(&e))
}

/// Keys of `[provider, workspace, rest...]` through `upper` (exclusive when
/// `open`), from the start of the prefix.
pub fn up_to(
    ws: &WorkspaceKey,
    rest: impl IntoIterator<Item = JsValue>,
    upper: &Array,
    open: bool,
) -> Result<IdbKeyRange, StoreError> {
    IdbKeyRange::bound_with_lower_open_and_upper_open(&key(ws, rest), upper, false, open)
        .map_err(|e| crate::idb::map_js_error(&e))
}

/// Keys after `lower` (exclusive when `open`) to the end of the prefix.
pub fn from(
    ws: &WorkspaceKey,
    rest: impl IntoIterator<Item = JsValue>,
    lower: &Array,
    open: bool,
) -> Result<IdbKeyRange, StoreError> {
    let upper = key(ws, rest);
    upper.push(&Array::new());
    IdbKeyRange::bound_with_lower_open_and_upper_open(lower, &upper, open, false)
        .map_err(|e| crate::idb::map_js_error(&e))
}

fn corrupt(field: &str) -> StoreError {
    StoreError::Other(format!("stored row has no usable `{field}`"))
}

/// A row being built.
pub struct Row(pub Object);

impl Row {
    pub fn new() -> Self {
        Row(Object::new())
    }

    pub fn set(&self, field: &str, v: &JsValue) -> &Self {
        // Setting a property of a plain object cannot fail.
        let _ = Reflect::set(&self.0, &s(field), v);
        self
    }

    pub fn str(&self, field: &str, v: &str) -> &Self {
        self.set(field, &s(v))
    }

    /// Absent for `None`, so an index over the field skips the row.
    pub fn opt_str(&self, field: &str, v: Option<&str>) -> &Self {
        match v {
            Some(v) => self.str(field, v),
            None => self,
        }
    }

    pub fn num(&self, field: &str, v: f64) -> &Self {
        self.set(field, &n(v))
    }

    pub fn int(&self, field: &str, v: i64) -> &Self {
        self.set(field, &i(v))
    }

    pub fn opt_int(&self, field: &str, v: Option<i64>) -> &Self {
        match v {
            Some(v) => self.int(field, v),
            None => self,
        }
    }

    pub fn flag(&self, field: &str, v: bool) -> &Self {
        self.set(field, &n(f64::from(u8::from(v))))
    }

    pub fn bytes(&self, field: &str, v: Option<&[u8]>) -> &Self {
        match v {
            Some(b) => self.set(field, &Uint8Array::from(b)),
            None => self,
        }
    }

    pub fn value(&self) -> JsValue {
        self.0.clone().into()
    }
}

/// A stored row being read.
pub struct Read<'a>(pub &'a JsValue);

impl Read<'_> {
    fn get(&self, field: &str) -> Option<JsValue> {
        Reflect::get(self.0, &s(field))
            .ok()
            .filter(|v| !v.is_undefined() && !v.is_null())
    }

    pub fn str(&self, field: &str) -> Result<String, StoreError> {
        self.get(field)
            .and_then(|v| v.as_string())
            .ok_or_else(|| corrupt(field))
    }

    pub fn opt_str(&self, field: &str) -> Option<String> {
        self.get(field).and_then(|v| v.as_string())
    }

    pub fn num(&self, field: &str) -> Result<f64, StoreError> {
        self.get(field)
            .and_then(|v| v.as_f64())
            .ok_or_else(|| corrupt(field))
    }

    pub fn int(&self, field: &str) -> Result<i64, StoreError> {
        self.num(field).map(|v| v as i64)
    }

    pub fn opt_int(&self, field: &str) -> Option<i64> {
        self.get(field).and_then(|v| v.as_f64()).map(|v| v as i64)
    }

    /// A count that is stored as a number; 0 when absent.
    pub fn count(&self, field: &str) -> u32 {
        self.opt_int(field)
            .map_or(0, |v| u32::try_from(v).unwrap_or(0))
    }

    pub fn flag(&self, field: &str) -> bool {
        self.opt_int(field).is_some_and(|v| v != 0)
    }

    pub fn bytes(&self, field: &str) -> Option<Vec<u8>> {
        self.get(field)
            .and_then(|v| v.dyn_into::<Uint8Array>().ok())
            .map(|a| a.to_vec())
    }

    pub fn array(&self, field: &str) -> Option<Array> {
        self.get(field).and_then(|v| v.dyn_into::<Array>().ok())
    }
}
