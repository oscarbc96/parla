//! A chart in a message: its data only. Surfaces draw it with their theme's
//! colours, and text surfaces show [`Chart::table`].

use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChartKind {
    Line,
    Area,
    Bar,
    /// One series; each category is a slice.
    Pie,
}

/// One named row of values, one per category; `None` is a gap.
#[derive(Clone, Debug, PartialEq)]
pub struct ChartSeries {
    pub name: Arc<str>,
    pub values: Vec<Option<f64>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Chart {
    pub title: Arc<str>,
    pub kind: ChartKind,
    pub categories: Vec<Arc<str>>,
    pub series: Vec<ChartSeries>,
    pub x_label: Option<Arc<str>>,
    pub y_label: Option<Arc<str>>,
}

impl Chart {
    /// The data as a table: a header row (the category axis and the series
    /// names), then one row per category. `number` formats a value; a gap is
    /// an empty cell.
    pub fn table(&self, number: impl Fn(f64) -> String) -> Vec<Vec<String>> {
        let mut rows = Vec::with_capacity(self.categories.len() + 1);
        let mut head = vec![self.x_label.as_deref().unwrap_or("").to_string()];
        head.extend(self.series.iter().map(|s| s.name.to_string()));
        rows.push(head);
        for (i, c) in self.categories.iter().enumerate() {
            let mut row = vec![c.to_string()];
            row.extend(self.series.iter().map(|s| {
                let v = s.values.get(i).copied().flatten();
                v.map(&number).unwrap_or_default()
            }));
            rows.push(row);
        }
        rows
    }
}
