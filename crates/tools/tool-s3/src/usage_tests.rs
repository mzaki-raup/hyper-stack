use super::*;
use hs_core::objstore::s3::{Bucket, Head, Listing, Object, Progress, Result};
use hs_core::objstore::store::{Backend, Caps};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use tokio_util::sync::CancellationToken;

/// A store of made-up objects, two to a page. `real` lists folder by folder.
struct Fake {
    keys: Vec<(&'static str, u64)>,
    real: bool,
    asked: AtomicU64,
    /// Cancel this once so many pages were asked for.
    stop: Option<(u64, CancellationToken)>,
}

impl Fake {
    fn new(keys: &[(&'static str, u64)], real: bool) -> Fake {
        Fake {
            keys: keys.to_vec(),
            real,
            asked: AtomicU64::new(0),
            stop: None,
        }
    }
}

#[async_trait::async_trait]
impl ObjectStore for Fake {
    fn backend(&self) -> Backend {
        Backend::S3
    }
    fn caps(&self) -> Caps {
        Caps {
            needs_directories: self.real,
            ..Caps::NONE
        }
    }
    async fn containers(&self) -> Result<Vec<Bucket>> {
        unreachable!()
    }
    async fn list(
        &self,
        _: &str,
        prefix: &str,
        delimited: bool,
        token: Option<&str>,
        _: u32,
    ) -> Result<Listing> {
        assert_eq!(delimited, self.real, "a flat walk of a flat store");
        let n = self.asked.fetch_add(1, Ordering::SeqCst) + 1;
        if let Some((after, cancel)) = &self.stop
            && n > *after
        {
            cancel.cancel();
            std::future::pending::<()>().await;
        }
        let mut objects = Vec::new();
        let mut prefixes = Vec::new();
        for (key, size) in &self.keys {
            let Some(rest) = key.strip_prefix(prefix) else {
                continue;
            };
            match rest.split_once('/') {
                Some((dir, _)) if delimited => {
                    let p = format!("{prefix}{dir}/");
                    if !prefixes.contains(&p) {
                        prefixes.push(p);
                    }
                }
                _ => objects.push(Object {
                    key: key.to_string(),
                    size: *size,
                    modified: String::new(),
                    etag: String::new(),
                    storage_class: String::new(),
                }),
            }
        }
        if delimited {
            // A server that names the folder itself must not send the walk
            // round for ever.
            prefixes.push(prefix.to_string());
        }
        let from: usize = token.map_or(0, |t| t.parse().unwrap());
        let next = (from + 2 < objects.len()).then(|| (from + 2).to_string());
        Ok(Listing {
            objects: objects.into_iter().skip(from).take(2).collect(),
            prefixes,
            next,
        })
    }
    async fn head(&self, _: &str, _: &str) -> Result<Head> {
        unreachable!("a file is never asked for on its own")
    }
    async fn get_bytes(&self, _: &str, _: &str) -> Result<Vec<u8>> {
        unreachable!()
    }
    async fn get_bytes_capped(&self, _: &str, _: &str, _: u64) -> Result<Vec<u8>> {
        unreachable!()
    }
    async fn download(
        &self,
        _: &str,
        _: &str,
        _: &Path,
        _: Progress,
        _: CancellationToken,
    ) -> Result<u64> {
        unreachable!()
    }
    async fn put_bytes(&self, _: &str, _: &str, _: Vec<u8>, _: &str) -> Result<()> {
        unreachable!()
    }
    async fn upload_file(
        &self,
        _: &str,
        _: &str,
        _: &Path,
        _: Progress,
        _: CancellationToken,
    ) -> Result<()> {
        unreachable!()
    }
    async fn delete(&self, _: &str, _: &str) -> Result<()> {
        unreachable!()
    }
    async fn delete_many(&self, _: &str, _: &[String]) -> Result<Vec<(String, String)>> {
        unreachable!()
    }
    async fn list_all_keys(&self, _: &str, _: &str) -> Result<Vec<String>> {
        unreachable!()
    }
}

const KEYS: [(&str, u64); 6] = [
    ("site/index.html", 10),
    ("site/img/a.png", 300),
    ("site/img/old/b.png", 500),
    ("site/logs/x.log", 40),
    ("site/logs/", 0),
    ("other/z", 9),
];

async fn go(f: &Fake, most: u64) -> std::result::Result<Usage, String> {
    walk(f, "b", "site/", most, &CancellationToken::new(), &|_| {}).await
}

fn told(f: &Folder) -> Vec<(Option<&str>, u64, u64)> {
    f.folders
        .iter()
        .map(|(n, f)| (Some(n.as_str()), f.size, f.count))
        .chain([(None, f.own_size, f.own_count)])
        .collect()
}

#[tokio::test]
async fn sizes_add_up_per_folder_whichever_way_the_store_is_walked() {
    for real in [false, true] {
        let u = go(&Fake::new(&KEYS, real), 100).await.unwrap();
        assert_eq!((u.root.size, u.root.count), (850, 5), "real: {real}");
        assert_eq!(
            told(&u.root),
            [(Some("img"), 800, 2), (Some("logs"), 40, 2), (None, 10, 1)]
        );
        assert_eq!(
            told(&u.root.folders["img"]),
            [(Some("old"), 500, 1), (None, 300, 1)]
        );
        assert!(!u.capped && !u.folded);
    }
}

#[tokio::test]
async fn the_cap_stops_the_walk_and_says_so() {
    let f = Fake::new(&KEYS, false);
    let u = go(&f, 3).await.unwrap();
    assert!(u.capped);
    assert_eq!(u.root.count, 3);
    // Exactly as many as the cap is the whole of it.
    assert!(!go(&f, 5).await.unwrap().capped);
}

#[tokio::test]
async fn a_cancelled_walk_ends_while_a_page_is_on_its_way() {
    let cancel = CancellationToken::new();
    let mut f = Fake::new(&KEYS, false);
    f.stop = Some((1, cancel.clone()));
    let r = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        walk(&f, "b", "site/", 100, &cancel, &|_| {}),
    )
    .await
    .expect("it ends");
    assert!(r.is_err());
}

#[test]
fn a_key_of_many_folders_is_counted_where_the_depth_ends() {
    let mut u = Usage::default();
    u.add(&"d/".repeat(DEEPEST + 5), 7);
    assert!(u.folded);
    assert_eq!((u.root.size, u.root.count), (7, 1));
    let (mut f, mut deep) = (&u.root, 0);
    while let Some(next) = f.folders.get("d") {
        (f, deep) = (next, deep + 1);
    }
    assert_eq!((deep, f.own_size), (DEEPEST, 7));
}

#[test]
fn areas_fill_the_map_in_proportion_and_never_overlap() {
    let map = egui::Rect::from_min_size(egui::pos2(10.0, 20.0), egui::vec2(600.0, 400.0));
    let sizes = [600.0, 600.0, 400.0, 300.0, 200.0, 200.0, 100.0];
    let got = areas(&sizes, map);
    let total: f64 = sizes.iter().sum();
    assert_eq!(got.len(), sizes.len());
    for (r, s) in got.iter().zip(sizes) {
        let want = s / total * 240_000.0;
        assert!((f64::from(r.area()) - want).abs() < want * 0.01, "{r:?}");
        assert!(map.expand(0.5).contains_rect(*r), "{r:?}");
        let ratio = r.width().max(r.height()) / r.width().min(r.height());
        assert!(ratio < 4.0, "{r:?}");
    }
    for (i, a) in got.iter().enumerate() {
        for b in &got[i + 1..] {
            assert!(!a.shrink(0.5).intersects(b.shrink(0.5)), "{a:?} {b:?}");
        }
    }
    assert!(areas(&[], map).is_empty());
}
