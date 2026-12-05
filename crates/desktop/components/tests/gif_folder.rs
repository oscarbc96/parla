//! My GIFs: the bounded, newest-first listing of the user's GIF folder and
//! the file-name search over it.

use std::path::Path;
use std::time::{Duration, SystemTime};

use components::gif_picker::folder::{filter, list_folder};

/// A GIF file whose header says `w` x `h`, modified `age` seconds ago.
fn gif(dir: &Path, name: &str, w: u16, h: u16, age: u64) {
    let mut bytes = b"GIF89a".to_vec();
    bytes.extend_from_slice(&w.to_le_bytes());
    bytes.extend_from_slice(&h.to_le_bytes());
    bytes.extend_from_slice(&[0, 0, 0, 0x3b]);
    let path = dir.join(name);
    std::fs::write(&path, bytes).unwrap();
    let f = std::fs::File::options().write(true).open(&path).unwrap();
    f.set_modified(SystemTime::now() - Duration::from_secs(age))
        .unwrap();
}

#[test]
fn lists_the_newest_gifs_first_and_stops_at_the_limit() {
    let dir = tempfile::tempdir().unwrap();
    gif(dir.path(), "old.gif", 4, 3, 300);
    gif(dir.path(), "new.GIF", 16, 9, 10);
    gif(dir.path(), "mid.gif", 1, 1, 100);
    std::fs::write(dir.path().join("note.txt"), "not a gif").unwrap();
    std::fs::write(dir.path().join("still.png"), "not a gif").unwrap();
    std::fs::create_dir(dir.path().join("sub.gif")).unwrap();

    let all = list_folder(dir.path(), 10).unwrap();
    let names: Vec<&str> = all.iter().map(|i| i.title.as_ref()).collect();
    assert_eq!(names, ["new", "mid", "old"], "newest first, GIFs only");
    assert_eq!(
        (all[0].width, all[0].height),
        (16, 9),
        "size from the header"
    );
    assert_eq!(
        all[0].local.as_deref(),
        Some(dir.path().join("new.GIF").as_path()),
        "the item names the file it sends"
    );
    assert!(all[0].bytes > 0);

    let two = list_folder(dir.path(), 2).unwrap();
    let names: Vec<&str> = two.iter().map(|i| i.title.as_ref()).collect();
    assert_eq!(names, ["new", "mid"], "bounded to the newest N");
}

#[test]
fn a_missing_folder_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    assert!(list_folder(&dir.path().join("gone"), 10).is_err());
}

#[test]
fn search_matches_every_word_of_the_file_name() {
    let dir = tempfile::tempdir().unwrap();
    gif(dir.path(), "party-parrot.gif", 4, 3, 30);
    gif(dir.path(), "Ship It.gif", 4, 3, 20);
    gif(dir.path(), "shipping.gif", 4, 3, 10);
    let all = list_folder(dir.path(), 10).unwrap();
    let titles = |q: &str| -> Vec<String> {
        filter(all.clone(), q)
            .into_iter()
            .map(|i| i.title.to_string())
            .collect()
    };
    assert_eq!(titles("ship"), ["shipping", "Ship It"]);
    assert_eq!(titles("SHIP it"), ["Ship It"]);
    assert_eq!(titles("  "), ["shipping", "Ship It", "party-parrot"]);
    assert!(titles("cat").is_empty());
}
