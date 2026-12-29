//! The geometry of a chart: axis values, gaps, thinned labels and slices.

use components::chart::{label_step, runs, share, slices, ticks};
use domain::{Chart, ChartKind, ChartSeries};
use gpui::px;

fn axis(values: &[f64]) -> Vec<f64> {
    ticks(values.iter().copied())
}

#[test]
fn the_axis_starts_at_zero_and_covers_every_value() {
    assert_eq!(axis(&[3.0, 41.0]), [0.0, 10.0, 20.0, 30.0, 40.0, 50.0]);
    assert_eq!(axis(&[100.0]), [0.0, 20.0, 40.0, 60.0, 80.0, 100.0]);
}

#[test]
fn the_axis_goes_below_zero_only_for_negative_values() {
    assert_eq!(axis(&[-4.0, 6.0]), [-4.0, -2.0, 0.0, 2.0, 4.0, 6.0]);
    assert_eq!(axis(&[-5.0]), [-5.0, -4.0, -3.0, -2.0, -1.0, 0.0]);
}

#[test]
fn counts_get_whole_steps_and_fractions_stay_exact() {
    assert_eq!(axis(&[1.0, 2.0]), [0.0, 1.0, 2.0]);
    assert_eq!(axis(&[0.45]), [0.0, 0.1, 0.2, 0.3, 0.4, 0.5]);
}

#[test]
fn an_axis_without_a_range_is_still_an_axis() {
    assert_eq!(axis(&[]), [0.0, 1.0]);
    assert_eq!(axis(&[0.0, 0.0]), [0.0, 1.0]);
    assert_eq!(axis(&[f64::NAN, f64::INFINITY]), [0.0, 1.0]);
}

#[test]
fn a_huge_range_keeps_few_ticks() {
    for v in [1e-9, 7.3, 9.99e12, 1e300] {
        let t = axis(&[v]);
        assert!((3..=7).contains(&t.len()), "{v}: {} ticks", t.len());
        assert!(*t.last().unwrap() >= v, "{v} is covered");
    }
}

#[test]
fn extreme_values_get_an_axis_of_distinct_finite_marks() {
    for v in [
        &[5e-324][..],
        &[1e-310],
        &[3e-17],
        &[1e-299],
        &[1e308, -1e308],
        &[f64::MAX],
        &[f64::MIN],
    ] {
        let t = axis(v);
        assert!((2..=8).contains(&t.len()), "{v:?}: {t:?}");
        assert!(t.iter().all(|m| m.is_finite()), "{v:?}: {t:?}");
        assert!(t.windows(2).all(|w| w[0] < w[1]), "{v:?}: {t:?}");
        for v in v {
            let at = share(*v, &t);
            assert!((0.0..=1.0).contains(&at), "{v}: {at}");
        }
    }
    assert_eq!(share(5.0, &[0.0, 10.0]), 0.5);
}

#[test]
fn a_gap_ends_a_line() {
    let v = [None, Some(1.0), Some(2.0), None, Some(3.0)];
    assert_eq!(runs(&v), [1..3, 4..5]);
    assert!(runs(&[None, None]).is_empty());
}

#[test]
fn labels_are_thinned_until_they_fit() {
    assert_eq!(label_step(px(60.0), px(40.0)), 1);
    assert_eq!(label_step(px(30.0), px(40.0)), 2);
    assert_eq!(label_step(px(10.0), px(40.0)), 5);
    assert_eq!(label_step(px(0.0), px(40.0)), 1);
}

#[test]
fn slices_share_the_circle_and_skip_what_has_no_size() {
    let chart = Chart {
        title: "".into(),
        kind: ChartKind::Pie,
        categories: ["a", "b", "c", "d"].map(Into::into).to_vec(),
        series: vec![ChartSeries {
            name: "".into(),
            values: vec![Some(1.0), None, Some(-2.0), Some(3.0)],
        }],
        x_label: None,
        y_label: None,
    };
    assert_eq!(slices(&chart), [(0, 0.0..0.25), (3, 0.25..1.0)]);
}
