use std::any::Any;
use std::fmt;
use std::sync::Arc;

/// Typed provider extension: carries whatever the provider returns that the
/// neutral model has no field for. Only the owning provider downcasts it.
#[derive(Clone, Default)]
pub struct ProviderExt(Option<Arc<ExtInner>>);

struct ExtInner {
    value: Arc<dyn Any + Send + Sync>,
    type_name: &'static str,
}

impl ProviderExt {
    pub fn none() -> Self {
        Self(None)
    }

    pub fn new<T: Any + Send + Sync>(v: T) -> Self {
        Self(Some(Arc::new(ExtInner {
            value: Arc::new(v),
            type_name: std::any::type_name::<T>(),
        })))
    }

    pub fn get<T: Any>(&self) -> Option<&T> {
        self.0.as_ref()?.value.downcast_ref::<T>()
    }

    /// Whether both are the same extension: clones of one value, or both
    /// none. Equal values built apart are not the same.
    pub fn ptr_eq(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        }
    }

    /// A number that differs between two live extensions that are not
    /// [`Self::ptr_eq`]; zero for none. Only for change detection: it may be
    /// reused once the extension is dropped.
    pub fn identity(&self) -> usize {
        self.0.as_ref().map_or(0, |i| Arc::as_ptr(i) as usize)
    }
}

impl fmt::Debug for ProviderExt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.0 {
            Some(i) => write!(f, "ProviderExt({})", i.type_name),
            None => f.write_str("ProviderExt(none)"),
        }
    }
}
