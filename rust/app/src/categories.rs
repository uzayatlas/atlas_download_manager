//! Categories (`shared/app/.../util/category/`): `CategoryManager`, `Category`,
//! `DefaultCategories`, `CategoryFileStorage`.
//!
//! One file, `config/download_db/categories/categories.json`, with Kotlin's fields in Kotlin's
//! order, the computed `hasFileTypes`, `hasUrlPattern`, `filterCount` and `hasFilters`
//! included (kotlinx writes class-body properties that have a backing field). When the file is
//! missing the six default categories are made under the default download folder, their
//! folders created, and every download sorted into them by name. The list is written at most
//! every 500 ms (`sample`), and once at boot.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};

/// The `sample` period of the saver.
const SAVE_EVERY: Duration = Duration::from_millis(500);

fn yes() -> bool {
    true
}

/// `Category`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Category {
    pub id: i64,
    pub name: String,
    pub icon: String,
    pub path: String,
    #[serde(default = "yes")]
    pub use_path: bool,
    #[serde(default)]
    pub accepted_file_types: Vec<String>,
    #[serde(default)]
    pub accepted_url_patterns: Vec<String>,
    #[serde(default)]
    pub items: Vec<i64>,
    /// The computed properties: read back as written, set again by every copy (`copy` runs
    /// the initializers).
    #[serde(default)]
    has_file_types: Option<bool>,
    #[serde(default)]
    has_url_pattern: Option<bool>,
    #[serde(default)]
    filter_count: Option<i32>,
    #[serde(default)]
    has_filters: Option<bool>,
}

/// Kotlin's `equals(ignoreCase = true)` for one character: the same, or the same in upper
/// case, or in lower case.
fn same_char(a: char, b: char) -> bool {
    a == b || {
        let mut au = a.to_uppercase();
        let mut bu = b.to_uppercase();
        let upper = au.len() == 1 && bu.len() == 1 && au.next() == bu.next();
        let mut al = a.to_lowercase();
        let mut bl = b.to_lowercase();
        upper || (al.len() == 1 && bl.len() == 1 && al.next() == bl.next())
    }
}

/// `String.endsWith(suffix, ignoreCase = true)`.
fn ends_with_ignore_case(text: &str, suffix: &str) -> bool {
    let t: Vec<char> = text.chars().collect();
    let s: Vec<char> = suffix.chars().collect();
    s.len() <= t.len()
        && t[t.len() - s.len()..]
            .iter()
            .zip(&s)
            .all(|(&a, &b)| same_char(a, b))
}

/// Where `needle` first occurs in `hay` from `from` on, comparing without case.
fn find_from(hay: &[char], needle: &[char], from: usize) -> Option<usize> {
    (from..=hay.len().checked_sub(needle.len())?).find(|&i| {
        hay[i..i + needle.len()]
            .iter()
            .zip(needle)
            .all(|(&a, &b)| same_char(a, b))
    })
}

/// `wildcardMatch`: the pattern split at `*`, each piece quoted, joined with `.*`, matched
/// anywhere in the input without case (`containsMatchIn`). The pieces must appear in order.
pub fn wildcard_match(pattern: &str, input: &str) -> bool {
    let hay: Vec<char> = input.chars().collect();
    let mut at = 0;
    for piece in pattern.split('*') {
        let piece: Vec<char> = piece.chars().collect();
        match find_from(&hay, &piece, at) {
            Some(i) => at = i + piece.len(),
            None => return false,
        }
    }
    true
}

/// `CategoryManager.DEFAULT_CATEGORY_END_ID`: custom categories start after it.
const DEFAULT_CATEGORY_END_ID: i64 = 100;

/// What the category window submits.
#[derive(Debug, Clone)]
pub struct NewCategory {
    pub name: String,
    /// `icon:<name>`.
    pub icon: String,
    pub path: String,
    pub use_path: bool,
    pub file_types: Vec<String>,
    pub url_patterns: Vec<String>,
}

impl NewCategory {
    /// `submit`: the types and patterns split at spaces, blanks and repeats dropped, only when
    /// their box is checked.
    pub fn words(enabled: bool, text: &str) -> Vec<String> {
        if !enabled {
            return Vec::new();
        }
        let mut out: Vec<String> = Vec::new();
        for w in text.split(' ').filter(|w| !w.trim().is_empty()) {
            if !out.iter().any(|o| o == w) {
                out.push(w.to_string());
            }
        }
        out
    }
}

impl Category {
    fn new(id: i64, name: &str, icon: &str, path: String, types: &[&str]) -> Self {
        Category {
            id,
            name: name.to_string(),
            icon: icon.to_string(),
            path,
            use_path: true,
            accepted_file_types: types.iter().map(|t| t.to_string()).collect(),
            accepted_url_patterns: Vec::new(),
            items: Vec::new(),
            has_file_types: None,
            has_url_pattern: None,
            filter_count: None,
            has_filters: None,
        }
        .copied()
    }

    /// `copy(...)`: the computed properties set again from the fields.
    fn copied(mut self) -> Self {
        let has_file_types = !self.accepted_file_types.is_empty();
        let has_url_pattern = !self.accepted_url_patterns.is_empty();
        let count = i32::from(has_file_types) + i32::from(has_url_pattern);
        self.has_file_types = Some(has_file_types);
        self.has_url_pattern = Some(has_url_pattern);
        self.filter_count = Some(count);
        self.has_filters = Some(count > 0);
        self
    }

    /// The computed properties as Kotlin holds them: decoded, or from the initializers.
    fn holds(&self) -> (bool, bool, bool) {
        let fresh = self.clone().copied();
        (
            self.has_file_types
                .or(fresh.has_file_types)
                .unwrap_or(false),
            self.has_url_pattern
                .or(fresh.has_url_pattern)
                .unwrap_or(false),
            self.has_filters.or(fresh.has_filters).unwrap_or(false),
        )
    }

    /// The file form: every computed property written.
    fn written(&self) -> Self {
        let fresh = self.clone().copied();
        Category {
            has_file_types: self.has_file_types.or(fresh.has_file_types),
            has_url_pattern: self.has_url_pattern.or(fresh.has_url_pattern),
            filter_count: self.filter_count.or(fresh.filter_count),
            has_filters: self.has_filters.or(fresh.has_filters),
            ..self.clone()
        }
    }

    /// `acceptFileName`: any name when there are no types, else a name ending in `.<type>`.
    pub fn accept_file_name(&self, file_name: &str) -> bool {
        let (has_file_types, _, _) = self.holds();
        !has_file_types
            || self
                .accepted_file_types
                .iter()
                .any(|ext| ends_with_ignore_case(file_name, &format!(".{ext}")))
    }

    /// `acceptUrl`.
    pub fn accept_url(&self, url: &str) -> bool {
        let (_, has_url_pattern, _) = self.holds();
        !has_url_pattern
            || self
                .accepted_url_patterns
                .iter()
                .any(|p| wildcard_match(p, url))
    }

    /// `withExtraItems`.
    fn with_extra_items(&self, new_items: &[i64]) -> Self {
        let mut items = self.items.clone();
        for id in new_items {
            if !items.contains(id) {
                items.push(*id);
            }
        }
        Category {
            items,
            ..self.clone()
        }
        .copied()
    }

    /// `getDownloadPath`.
    pub fn download_path(&self) -> Option<&str> {
        self.use_path.then_some(self.path.as_str())
    }
}

/// `DefaultCategories.getDefaultCategories`: paths are `File(defaultDownloadFolder, name)`.
pub fn default_categories(download_folder: &Path) -> Vec<Category> {
    let relative = |name: &str| {
        atlas_engine::names::java_path(&download_folder.join(name))
            .to_string_lossy()
            .into_owned()
    };
    vec![
        Category::new(
            0,
            "Compressed",
            "icon:zipFile",
            relative("Compressed"),
            &[
                "zip", "rar", "7z", "tar", "gz", "bz2", "xz", "iso", "dmg", "tgz",
            ],
        ),
        Category::new(
            1,
            "Programs",
            "icon:applicationFile",
            relative("Programs"),
            &[
                "apk", "exe", "msi", "bat", "sh", "jar", "app", "deb", "rpm", "bin",
            ],
        ),
        Category::new(
            2,
            "Videos",
            "icon:videoFile",
            relative("Videos"),
            &[
                "mp4", "avi", "mkv", "mov", "wmv", "flv", "webm", "m4v", "3gp", "mpeg", "ts",
            ],
        ),
        Category::new(
            3,
            "Music",
            "icon:musicFile",
            relative("Music"),
            &["mp3", "wav", "aac", "flac", "ogg", "aiff", "wma", "m4a"],
        ),
        Category::new(
            4,
            "Pictures",
            "icon:pictureFile",
            relative("Pictures"),
            &[
                "jpg", "jpeg", "png", "gif", "bmp", "tiff", "tif", "svg", "webp", "heic", "ico",
                "raw", "psd",
            ],
        ),
        Category::new(
            5,
            "Documents",
            "icon:documentFile",
            relative("Documents"),
            &[
                "doc", "docx", "pdf", "txt", "rtf", "odt", "xls", "xlsx", "ppt", "pptx", "csv",
                "epub", "pages",
            ],
        ),
    ]
}

/// A download as the categories see it (`CategoryItemWithId`).
pub struct CategoryItem {
    pub id: i64,
    pub file_name: String,
    pub url: String,
}

/// `CategoryManager`.
pub struct CategoryManager {
    file: PathBuf,
    categories: Mutex<Vec<Category>>,
}

/// `Json { prettyPrint = true }`: four spaces.
fn pretty(categories: &[Category]) -> std::io::Result<String> {
    let written: Vec<Category> = categories.iter().map(Category::written).collect();
    let mut out = Vec::new();
    let formatter = serde_json::ser::PrettyFormatter::with_indent(b"    ");
    let mut serializer = serde_json::Serializer::with_formatter(&mut out, formatter);
    written
        .serialize(&mut serializer)
        .map_err(std::io::Error::other)?;
    String::from_utf8(out).map_err(std::io::Error::other)
}

/// `TransactionalFileSaver.writeText`: `<file>.tmp`, then a move over the file.
fn write_text(file: &Path, text: &str) -> std::io::Result<()> {
    if let Some(parent) = file.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut tmp = file.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, file)
}

/// `File.startsWith` and `relativeTo` on Windows: whole path parts, compared without case
/// (`File.equals`): the rest of `path`, empty when it is `base`; `None` when it is outside.
fn strip_prefix_ignoring_case(path: &Path, base: &Path) -> Option<PathBuf> {
    let same = |a: &std::path::Component, b: &std::path::Component| {
        a.as_os_str().to_string_lossy().to_lowercase()
            == b.as_os_str().to_string_lossy().to_lowercase()
    };
    let mut parts = path.components();
    for b in base.components() {
        if !parts.next().is_some_and(|a| same(&a, &b)) {
            return None;
        }
    }
    Some(parts.as_path().to_path_buf())
}

/// `createDirectoryIfNecessary`: the category's folder, when it uses one; errors are dropped.
fn prepare(category: &Category) {
    if let Some(path) = category.download_path() {
        let folder = Path::new(path);
        if !folder.exists() {
            let _ = std::fs::create_dir_all(folder);
        }
    }
}

impl CategoryManager {
    /// `boot`: the saved categories (a file that does not read is no categories), or `reset`
    /// when there is no file; then the saver.
    pub fn boot(db_dir: &Path, download_folder: &Path, downloads: Vec<CategoryItem>) -> Arc<Self> {
        let file = db_dir.join("categories").join("categories.json");
        let manager = Arc::new(CategoryManager {
            categories: Mutex::new(Vec::new()),
            file: file.clone(),
        });
        if file.exists() {
            let read = std::fs::read_to_string(&file)
                .ok()
                .and_then(|t| serde_json::from_str::<Vec<Category>>(&t).ok())
                .unwrap_or_default();
            *manager.lock() = read;
        } else {
            manager.reset(download_folder, &downloads);
        }
        let weak = Arc::downgrade(&manager);
        tokio::spawn(async move {
            let mut written: Option<Vec<Category>> = None;
            let mut tick = tokio::time::interval(SAVE_EVERY);
            tick.tick().await;
            loop {
                tick.tick().await;
                let Some(manager) = weak.upgrade() else {
                    break;
                };
                let now = manager.all();
                if written.as_ref() != Some(&now)
                    && let Ok(text) = pretty(&now)
                    && write_text(&manager.file, &text).is_ok()
                {
                    written = Some(now);
                }
            }
        });
        manager
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<Category>> {
        self.categories.lock().expect("categories lock")
    }

    /// `reset`: the default categories, their folders, and every download sorted into them.
    pub fn reset(&self, download_folder: &Path, downloads: &[CategoryItem]) {
        let defaults = default_categories(download_folder);
        defaults.iter().for_each(prepare);
        *self.lock() = defaults;
        self.auto_add(downloads);
    }

    pub fn all(&self) -> Vec<Category> {
        self.lock().clone()
    }

    /// `getCategoryOf`: among categories with filters that accept the name and the link, those
    /// with link patterns first, then fewer patterns, then with file types, then fewer types.
    pub fn category_of(&self, file_name: &str, url: &str) -> Option<Category> {
        let mut found: Vec<Category> = self
            .all()
            .into_iter()
            .filter(|c| c.holds().2 && c.accept_file_name(file_name) && c.accept_url(url))
            .collect();
        found.sort_by(|a, b| {
            let (at, ap, _) = a.holds();
            let (bt, bp, _) = b.holds();
            bp.cmp(&ap)
                .then(
                    a.accepted_url_patterns
                        .len()
                        .cmp(&b.accepted_url_patterns.len()),
                )
                .then(bt.cmp(&at))
                .then(
                    a.accepted_file_types
                        .len()
                        .cmp(&b.accepted_file_types.len()),
                )
        });
        found.into_iter().next()
    }

    /// `autoAddItemsToCategoriesBasedOnFileNames`.
    pub fn auto_add(&self, downloads: &[CategoryItem]) {
        let mut by_category: Vec<(i64, Vec<i64>)> = Vec::new();
        for item in downloads {
            let Some(category) = self.category_of(&item.file_name, &item.url) else {
                continue;
            };
            match by_category.iter_mut().find(|(id, _)| *id == category.id) {
                Some((_, ids)) => ids.push(item.id),
                None => by_category.push((category.id, vec![item.id])),
            }
        }
        let mut categories = self.lock();
        for (id, ids) in by_category {
            for c in categories.iter_mut().filter(|c| c.id == id) {
                *c = c.with_extra_items(&ids);
            }
        }
    }

    /// `reorderCategory`: the category at `from` goes to `to`, the ones between move up.
    pub fn reorder(&self, from: usize, to: usize) {
        let mut categories = self.lock();
        if from < categories.len() && to < categories.len() {
            let moved = categories.remove(from);
            categories.insert(to, moved);
        }
    }

    /// `addItemsToCategory`: out of every category, into this one (if there is one).
    pub fn add_items(&self, category_id: i64, ids: &[i64]) {
        let mut categories = self.lock();
        let updated: Vec<Category> = categories
            .iter()
            .map(|c| without(c, ids))
            .map(|c| {
                if c.id == category_id {
                    c.with_extra_items(ids)
                } else {
                    c
                }
            })
            .collect();
        *categories = updated;
    }

    /// `addCustomCategory`: the next id after the highest, at least after the default ids
    /// (`DEFAULT_CATEGORY_END_ID`), then its folder.
    pub fn add_custom(&self, new: NewCategory) -> i64 {
        let mut categories = self.lock();
        let id = categories
            .iter()
            .map(|c| c.id)
            .max()
            .map_or(DEFAULT_CATEGORY_END_ID, |m| m.max(DEFAULT_CATEGORY_END_ID))
            + 1;
        let mut category = Category::new(id, &new.name, &new.icon, new.path, &[]);
        category.use_path = new.use_path;
        category.accepted_file_types = new.file_types;
        category.accepted_url_patterns = new.url_patterns;
        let category = category.copied();
        prepare(&category);
        categories.push(category);
        id
    }

    /// `persistFolder` for a category: its folder, used from now on.
    pub fn set_folder(&self, category_id: i64, folder: &str) {
        let mut categories = self.lock();
        for c in categories.iter_mut().filter(|c| c.id == category_id) {
            let mut updated = c.clone();
            updated.path = folder.to_string();
            updated.use_path = true;
            *c = updated.copied();
        }
    }

    /// `updateCategoryFoldersBasedOnDefaultDownloadFolder`: a category whose folder is inside the
    /// previous download folder (whole path parts) moves to the same place in the new one.
    pub fn move_folders(&self, previous: &Path, current: &Path) {
        let absolute = |p: &Path| std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf());
        let (previous, current) = (absolute(previous), absolute(current));
        let mut categories = self.lock();
        for c in categories.iter_mut() {
            let path = absolute(Path::new(&c.path));
            if let Some(relative) = strip_prefix_ignoring_case(&path, &previous) {
                let moved = if relative.as_os_str().is_empty() {
                    current.clone()
                } else {
                    current.join(relative)
                };
                c.path = atlas_engine::names::java_path(&moved)
                    .to_string_lossy()
                    .into_owned();
            }
        }
    }

    /// `getCategoryById`.
    pub fn get(&self, id: i64) -> Option<Category> {
        self.lock().iter().find(|c| c.id == id).cloned()
    }

    /// The edit window's `submit` (`updateCategory` keeping the items); its folder made.
    pub fn update(&self, id: i64, new: NewCategory) {
        let mut categories = self.lock();
        for c in categories.iter_mut().filter(|c| c.id == id) {
            let mut category = Category::new(id, &new.name, &new.icon, new.path.clone(), &[]);
            category.use_path = new.use_path;
            category.accepted_file_types = new.file_types.clone();
            category.accepted_url_patterns = new.url_patterns.clone();
            category.items = c.items.clone();
            let category = category.copied();
            prepare(&category);
            *c = category;
        }
    }

    /// `deleteCategory`: its downloads stay.
    pub fn delete(&self, id: i64) {
        self.lock().retain(|c| c.id != id);
    }

    /// `DefaultCategories.isDefault`: the categories are the default ones, items aside.
    pub fn is_default(&self, download_folder: &Path) -> bool {
        let plain = |c: &Category| {
            let mut c = c.clone().written();
            c.items.clear();
            c
        };
        let defaults: Vec<Category> = default_categories(download_folder)
            .iter()
            .map(plain)
            .collect();
        let now: Vec<Category> = self.all().iter().map(plain).collect();
        defaults == now
    }

    /// `removeItemInCategories`.
    pub fn remove_items(&self, ids: &[i64]) {
        let mut categories = self.lock();
        let updated: Vec<Category> = categories.iter().map(|c| without(c, ids)).collect();
        *categories = updated;
    }
}

/// `removedItemIds` for one category: a copy without those items.
fn without(category: &Category, ids: &[i64]) -> Category {
    Category {
        items: category
            .items
            .iter()
            .copied()
            .filter(|i| !ids.contains(i))
            .collect(),
        ..category.clone()
    }
    .copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn categories_are_reordered() {
        let manager = CategoryManager {
            file: PathBuf::from("unused"),
            categories: Mutex::new(default_categories(Path::new("d"))),
        };
        let ids = || manager.all().iter().map(|c| c.id).collect::<Vec<_>>();
        let mut expected = ids();
        manager.reorder(0, 2);
        expected[..3].rotate_left(1);
        assert_eq!(ids(), expected);
        manager.reorder(2, 0);
        expected[..3].rotate_right(1);
        assert_eq!(ids(), expected);
        manager.reorder(0, 99);
        assert_eq!(ids(), expected);
    }

    #[test]
    fn folders_move_with_the_download_folder() {
        let manager = CategoryManager {
            file: PathBuf::from("unused"),
            categories: Mutex::new(default_categories(Path::new(r"C:\Downloads\Atlas"))),
        };
        manager.lock()[0].path = r"C:\Other\Zip".into();
        manager.lock()[1].path = r"c:\downloads\atlas".into();
        manager.move_folders(Path::new(r"C:\Downloads\Atlas"), Path::new(r"D:\New"));
        let paths: Vec<String> = manager.all().into_iter().map(|c| c.path).collect();
        assert_eq!(paths[0], r"C:\Other\Zip");
        assert_eq!(paths[1], r"D:\New");
        assert!(
            paths[2..].iter().all(|p| p.starts_with(r"D:\New\")),
            "{paths:?}"
        );
        assert_eq!(
            strip_prefix_ignoring_case(Path::new(r"C:\ab\c"), Path::new(r"C:\a")),
            None
        );
    }

    /// `getCategoryOfItem`.
    fn category_of_item(manager: &CategoryManager, id: i64) -> Option<i64> {
        manager
            .all()
            .into_iter()
            .find(|c| c.items.contains(&id))
            .map(|c| c.id)
    }

    #[test]
    fn default_file_matches_kotlin() {
        let text = pretty(&default_categories(Path::new(
            r"C:\Users\Atlas\Downloads\Atlas",
        )))
        .unwrap();
        let first = "[\n    {\n        \"id\": 0,\n        \"name\": \"Compressed\",\n        \"icon\": \"icon:zipFile\",\n        \"path\": \"C:\\\\Users\\\\Atlas\\\\Downloads\\\\Atlas\\\\Compressed\",\n        \"usePath\": true,\n        \"acceptedFileTypes\": [\n            \"zip\",";
        assert!(text.starts_with(first), "{text}");
        assert!(text.contains("        \"acceptedUrlPatterns\": [],\n        \"items\": [],\n        \"hasFileTypes\": true,\n        \"hasUrlPattern\": false,\n        \"filterCount\": 1,\n        \"hasFilters\": true\n    },"));
        assert!(text.ends_with("        \"hasFilters\": true\n    }\n]"));
    }

    #[test]
    fn sorts_by_name_and_link() {
        let manager = CategoryManager {
            file: PathBuf::new(),
            categories: Mutex::new(default_categories(Path::new("d"))),
        };
        assert_eq!(
            manager.category_of("a.MP4", "http://x/a.MP4").map(|c| c.id),
            Some(2)
        );
        assert_eq!(manager.category_of("a.tar.gz", "").map(|c| c.id), Some(0));
        assert_eq!(manager.category_of("a.bin2", ""), None);
        manager.add_items(2, &[7]);
        manager.add_items(999, &[8]);
        manager.add_items(3, &[7]);
        assert_eq!(category_of_item(&manager, 7), Some(3));
        assert_eq!(category_of_item(&manager, 8), None);
        manager.remove_items(&[7]);
        assert!(manager.all().iter().all(|c| c.items.is_empty()));
    }

    #[test]
    fn wildcards() {
        assert!(wildcard_match(
            "*.example.com/*",
            "https://cdn.EXAMPLE.com/a"
        ));
        assert!(wildcard_match("", "anything"));
        assert!(wildcard_match("a*b*c", "xxAyyBzzC"));
        assert!(!wildcard_match("a*b", "ba"));
        assert!(wildcard_match("a.b", "A.B"));
        assert!(!wildcard_match("a.b", "axb"));
    }
}
