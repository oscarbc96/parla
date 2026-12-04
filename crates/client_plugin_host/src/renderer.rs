//! Link renderers: which `[[renderers]]` entry takes a URL, and the guest
//! call through the `renderer` export. The tree that comes back is converted
//! and validated here before the app draws it.

use std::time::Duration;

use client_plugin_view::ViewTree;
use url::Url;
use wasmtime::component::{ComponentType, Lift};

use crate::api::parla::client_plugin::view as wit;
use crate::engine::{PluginEngine, PluginInstance};
use crate::guest::{self, GuestError};
use crate::linker::Handling;
use crate::manifest::{Manifest, Renderer};
use crate::view::{self, InvokeContext};

/// Deadline of one `render` call. Longer than the 300 ms a renderer that
/// only builds a tree needs: a renderer may run a local program through
/// `exec.run` (a plugin showing what the user's own command line tool
/// reports), and the time it waits for that program counts here.
pub const RENDER_DEADLINE: Duration = Duration::from_secs(5);

/// Shortest time a rendered tree is cached, in seconds.
pub const MIN_CACHE_SECONDS: u32 = 30;

const INTERFACE: (&str, &str) = ("parla:client-plugin/renderer@0.1.0", "renderer");

/// Why a `render` call failed. [`GuestError::Invalid`] and
/// [`GuestError::Limit`] are also what a tree that breaks the view rules
/// gives.
pub type RenderError = GuestError;

/// A rendered link: the validated tree and how long it may be cached.
#[derive(Clone, Debug, PartialEq)]
pub struct Rendered {
    pub tree: ViewTree,
    /// At least [`MIN_CACHE_SECONDS`].
    pub cache_seconds: u32,
}

/// The WIT `rendered` record.
#[derive(ComponentType, Lift)]
#[component(record)]
struct WitRendered {
    tree: wit::ViewTree,
    #[component(name = "cache-seconds")]
    cache_seconds: u32,
}

/// The first renderer of `manifest` with a pattern that matches `url`. The
/// patterns were parsed with the manifest; nothing is built here.
pub fn renderer_for<'a>(manifest: &'a Manifest, url: &Url) -> Option<&'a Renderer> {
    manifest
        .contributions
        .renderers
        .iter()
        .find(|r| r.link_patterns().iter().any(|p| p.matches(url)))
}

/// `renderer.render` for the link `url` under the host-assigned `view_id`,
/// which the instance owns from now on (`ui.update`, `ui.refresh-after` and
/// view events use it). The guest runs in the background: `ui.copy` and
/// `ui.open-url` are refused. The tree is validated and `cache_seconds`
/// raised to [`MIN_CACHE_SECONDS`]. Deadline: [`RENDER_DEADLINE`].
pub async fn render(
    engine: &PluginEngine,
    instance: &mut PluginInstance,
    view_id: &str,
    renderer_id: &str,
    url: &str,
    context: &InvokeContext,
) -> Result<Rendered, RenderError> {
    instance.own_view(view_id);
    let params = (
        view_id.to_owned(),
        renderer_id.to_owned(),
        url.to_owned(),
        view::context_to_wit(context),
    );
    let rendered: WitRendered = guest::call(
        engine,
        instance,
        INTERFACE,
        "render",
        params,
        RENDER_DEADLINE,
        Handling::Background,
    )
    .await?;
    let tree = view::checked_tree(rendered.tree, instance.grant()).map_err(|e| match e {
        client_plugin_view::ViewError::Invalid(why) => GuestError::Invalid(why),
        client_plugin_view::ViewError::Limit(why) => GuestError::Limit(why),
    })?;
    Ok(Rendered {
        tree,
        cache_seconds: rendered.cache_seconds.max(MIN_CACHE_SECONDS),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::{ManifestSource, parse};

    fn manifest() -> Manifest {
        parse(
            r#"id = "link-test"
name = "Links"
version = "0.1.0"
api = "0.1"

[[renderers]]
id = "pull"
patterns = ["code.example.test/*/*/pull/*"]

[[renderers]]
id = "issue"
patterns = ["code.example.test/*/*/issues/*", "code.example.test/*/*/issue/*"]
"#,
            ManifestSource::Package,
        )
        .expect("valid manifest")
    }

    fn id(url: &str) -> Option<String> {
        let m = manifest();
        renderer_for(&m, &Url::parse(url).unwrap()).map(|r| r.id.clone())
    }

    #[test]
    fn a_url_finds_its_renderer() {
        assert_eq!(
            id("https://code.example.test/o/r/pull/12").as_deref(),
            Some("pull")
        );
        assert_eq!(
            id("https://code.example.test/o/r/issue/3?x=1#top").as_deref(),
            Some("issue")
        );
        assert_eq!(id("https://code.example.test/o/r/pull/12/files"), None);
        assert_eq!(id("https://other.example.test/o/r/pull/12"), None);
        assert_eq!(id("ftp://code.example.test/o/r/pull/12"), None);
    }

    #[test]
    fn a_lookup_parses_no_pattern() {
        use crate::caps::CONSTRUCTIONS;

        let m = manifest();
        let hit = Url::parse("https://code.example.test/o/r/issue/3").unwrap();
        let miss = Url::parse("https://other.example.test/o/r/pull/12").unwrap();
        let before = CONSTRUCTIONS.with(std::cell::Cell::get);
        for _ in 0..500 {
            assert_eq!(renderer_for(&m, &hit).map(|r| r.id.as_str()), Some("issue"));
            assert!(renderer_for(&m, &miss).is_none());
        }
        let built = CONSTRUCTIONS.with(std::cell::Cell::get) - before;
        assert_eq!(built, 0, "1,000 lookups built {built} patterns");
    }
}
