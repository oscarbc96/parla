//! Pictures a plugin set for a view (`view:<key>` image sources): drawn when
//! set, the placeholder otherwise, freed with the view, and bounded.

use std::sync::Arc;

use client_plugin_view::{ImageBlock, Node, NodeKind, ViewTree};
use components::plugin_images::{
    self, MAX_VIEWS, MAX_VIEWS_PER_PLUGIN, OverLimit, PluginPicture, picture_size,
};
use components::plugin_view::{ViewUi, render_tree};
use gpui::{
    Context, IntoElement, ParentElement as _, Render, RenderImage, Styled as _, TestAppContext,
    VisualTestContext, Window, div,
};

fn picture(w: u32, h: u32) -> PluginPicture {
    let frame = image::RgbaImage::from_raw(w, h, vec![255; (w * h * 4) as usize]).unwrap();
    PluginPicture {
        image: Arc::new(RenderImage::new(vec![image::Frame::new(frame)])),
        width: w,
        height: h,
        bytes: (w * h * 4) as usize,
    }
}

fn image_tree(src: &str) -> Arc<ViewTree> {
    Arc::new(ViewTree {
        nodes: vec![
            Node {
                id: None,
                parent: None,
                kind: NodeKind::Column,
            },
            Node {
                id: None,
                parent: Some(0),
                kind: NodeKind::Image(ImageBlock {
                    src: src.into(),
                    alt: "Scene".into(),
                    width: None,
                    height: None,
                }),
            },
        ],
        header: None,
    })
}

struct Host {
    tree: Arc<ViewTree>,
    ui: ViewUi,
}

impl Render for Host {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(render_tree(
            &self.tree,
            &self.ui,
            std::rc::Rc::new(|_, _, _| {}),
            window,
            cx,
        ))
    }
}

fn host<'a>(cx: &'a mut TestAppContext, src: &str, view: &str) -> &'a mut VisualTestContext {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let tree = image_tree(src);
    let view = view.to_owned();
    let (_h, vcx) = cx.add_window_view(move |_, _| {
        let ui = ViewUi::new();
        ui.set_view(&view);
        Host { tree, ui }
    });
    vcx.run_until_parked();
    vcx
}

#[gpui::test]
fn an_image_node_with_a_set_key_draws_the_picture(cx: &mut TestAppContext) {
    cx.update(|cx| {
        plugin_images::set(cx, "p:1", "thumb", picture(4, 2)).unwrap();
    });
    let vcx = host(cx, "view:thumb", "p:1");
    assert!(vcx.debug_bounds("pv-image-picture").is_some());
    assert!(vcx.debug_bounds("pv-image-placeholder").is_none());
}

#[gpui::test]
fn an_unset_key_keeps_the_placeholder(cx: &mut TestAppContext) {
    cx.update(|cx| {
        plugin_images::set(cx, "p:1", "other", picture(4, 2)).unwrap();
    });
    let vcx = host(cx, "view:thumb", "p:1");
    assert!(vcx.debug_bounds("pv-image-picture").is_none());
    assert!(vcx.debug_bounds("pv-image-placeholder").is_some());
}

#[gpui::test]
fn a_picture_of_another_view_is_not_shown(cx: &mut TestAppContext) {
    cx.update(|cx| {
        plugin_images::set(cx, "p:2", "thumb", picture(4, 2)).unwrap();
    });
    let vcx = host(cx, "view:thumb", "p:1");
    assert!(vcx.debug_bounds("pv-image-picture").is_none());
}

#[gpui::test]
fn an_assets_source_stays_a_placeholder(cx: &mut TestAppContext) {
    cx.update(|cx| {
        plugin_images::set(cx, "p:1", "thumb", picture(4, 2)).unwrap();
    });
    let vcx = host(cx, "assets/a.png", "p:1");
    assert!(vcx.debug_bounds("pv-image-placeholder").is_some());
}

#[gpui::test]
fn a_set_key_is_replaced_and_a_closed_view_is_forgotten(cx: &mut TestAppContext) {
    cx.update(|cx| {
        plugin_images::set(cx, "p:1", "a", picture(4, 4)).unwrap();
        plugin_images::set(cx, "p:1", "a", picture(2, 2)).unwrap();
        let got = plugin_images::get(cx, "p:1", "a").unwrap();
        assert_eq!((got.width, got.height), (2, 2));
        plugin_images::forget(cx, "p:1");
        assert!(plugin_images::get(cx, "p:1", "a").is_none());
        assert_eq!(plugin_images::view_count(cx), 0);
    });
}

#[gpui::test]
fn forgetting_a_plugin_frees_its_views_only(cx: &mut TestAppContext) {
    cx.update(|cx| {
        plugin_images::set(cx, "p:1", "a", picture(2, 2)).unwrap();
        plugin_images::set(cx, "p:2", "a", picture(2, 2)).unwrap();
        plugin_images::set(cx, "pp:1", "a", picture(2, 2)).unwrap();
        plugin_images::forget_plugin(cx, "p");
        assert!(plugin_images::get(cx, "p:1", "a").is_none());
        assert!(plugin_images::get(cx, "p:2", "a").is_none());
        assert!(plugin_images::get(cx, "pp:1", "a").is_some());
    });
}

#[gpui::test]
fn the_registry_keeps_the_newest_views_within_its_cap(cx: &mut TestAppContext) {
    cx.update(|cx| {
        let mut evicted = Vec::new();
        for n in 0..(MAX_VIEWS + 5) {
            // One view per plugin: the per-plugin cap is not what is tested.
            let view = format!("q{n}:1");
            evicted.extend(plugin_images::set(cx, &view, "a", picture(2, 2)).unwrap());
        }
        assert_eq!(plugin_images::view_count(cx), MAX_VIEWS);
        assert!(plugin_images::get(cx, "q0:1", "a").is_none());
        assert!(plugin_images::get(cx, &format!("q{}:1", MAX_VIEWS + 4), "a").is_some());
        // Every evicted view is named, so the caller draws it again.
        assert_eq!(evicted.len(), 5);
        assert_eq!(evicted[0], "q0:1");
    });
}

#[gpui::test]
fn setting_a_view_again_moves_it_to_the_back_of_the_eviction_order(cx: &mut TestAppContext) {
    cx.update(|cx| {
        for n in 0..MAX_VIEWS {
            plugin_images::set(cx, &format!("q{n}:1"), "a", picture(2, 2)).unwrap();
        }
        // The oldest view is set again: the next one goes first.
        plugin_images::set(cx, "q0:1", "b", picture(2, 2)).unwrap();
        let evicted = plugin_images::set(cx, "new:1", "a", picture(2, 2)).unwrap();
        assert_eq!(evicted, ["q1:1"]);
        assert!(plugin_images::get(cx, "q0:1", "a").is_some());
    });
}

#[gpui::test]
fn a_plugin_holds_pictures_in_at_most_eight_views(cx: &mut TestAppContext) {
    cx.update(|cx| {
        for n in 0..MAX_VIEWS_PER_PLUGIN {
            plugin_images::set(cx, &format!("p:{n}"), "a", picture(2, 2)).unwrap();
        }
        assert_eq!(
            plugin_images::set(cx, "p:99", "a", picture(2, 2)),
            Err(OverLimit)
        );
        // A view it already holds takes more keys; another plugin is not held.
        plugin_images::set(cx, "p:0", "b", picture(2, 2)).unwrap();
        plugin_images::set(cx, "other:1", "a", picture(2, 2)).unwrap();
    });
}

#[gpui::test]
fn the_revision_moves_when_a_picture_is_set_or_freed(cx: &mut TestAppContext) {
    cx.update(|cx| {
        assert_eq!(plugin_images::revision(cx, "p:1"), 0);
        plugin_images::set(cx, "p:1", "a", picture(2, 2)).unwrap();
        let first = plugin_images::revision(cx, "p:1");
        assert_ne!(first, 0);
        plugin_images::set(cx, "p:1", "a", picture(2, 2)).unwrap();
        let second = plugin_images::revision(cx, "p:1");
        assert_ne!(second, first);
        plugin_images::forget(cx, "p:1");
        assert_eq!(plugin_images::revision(cx, "p:1"), 0);
    });
}

#[test]
fn a_picture_is_drawn_at_its_own_size_inside_the_media_box() {
    let max = (360.0, 240.0);
    assert_eq!(
        picture_size(None, None, (100.0, 50.0), max, 8.0),
        (100.0, 50.0)
    );
    // Larger than the box: scaled down, aspect kept.
    assert_eq!(
        picture_size(None, None, (720.0, 480.0), max, 8.0),
        (360.0, 240.0)
    );
    assert_eq!(
        picture_size(None, None, (1000.0, 250.0), max, 8.0),
        (360.0, 90.0)
    );
    // A width given by the plugin sets the height from the aspect.
    assert_eq!(
        picture_size(Some(200), None, (100.0, 50.0), max, 8.0),
        (200.0, 100.0)
    );
}
