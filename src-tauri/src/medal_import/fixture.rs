//! Synthetic Medal folders for tests, shaped like the research report's description (made-up
//! games and titles; nothing from a real Medal install).

use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};

/// A clip in the fake Medal list.
#[derive(Debug, Clone)]
pub struct ListedClip {
    pub uuid: String,
    pub folder: &'static str,
    pub file_name: &'static str,
    pub title: &'static str,
    pub category: &'static str,
    /// Whether the file is on disk.
    pub file: bool,
    /// `local` or `published`.
    pub status: &'static str,
    pub created: f64,
    pub bytes: Vec<u8>,
    /// In Medal's `Edits` folder (no game folder) rather than `Clips\<folder>`.
    pub edit: bool,
}

/// When the fake clips were recorded: 2026-12-01 12:00:00 UTC.
pub const CREATED: i64 = 1_796_126_400;

impl ListedClip {
    pub fn local(folder: &'static str, file_name: &'static str) -> Self {
        ListedClip {
            uuid: String::new(),
            folder,
            file_name,
            title: "Untitled",
            category: "cat-1",
            file: true,
            status: "local",
            created: CREATED as f64 + 0.5,
            bytes: format!("video of {file_name}").into_bytes(),
            edit: false,
        }
    }

    /// An edit in `Edits`, listed by Medal (game `cat-1` unless changed).
    pub fn edit(file_name: &'static str) -> Self {
        ListedClip { edit: true, ..Self::local("", file_name) }
    }

    pub fn cloud_only(folder: &'static str, file_name: &'static str) -> Self {
        ListedClip { file: false, status: "published", ..Self::local(folder, file_name) }
    }
}

/// `<tmp>\AppData\Medal\store\*.json` and a capture folder `<tmp>\Medal Capture`.
pub struct FakeMedal {
    dir: tempfile::TempDir,
    folder: PathBuf,
    clips: RefCell<Vec<ListedClip>>,
    games: RefCell<Vec<Value>>,
    extra: RefCell<Vec<Value>>,
}

impl FakeMedal {
    pub fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let medal = FakeMedal {
            folder: dir.path().join("Medal Capture"),
            dir,
            clips: RefCell::new(Vec::new()),
            games: RefCell::new(Vec::new()),
            extra: RefCell::new(Vec::new()),
        };
        fs::create_dir_all(medal.folder().join("Clips")).unwrap();
        fs::create_dir_all(medal.folder().join(".Thumbnails")).unwrap();
        let folder = medal.folder().to_string_lossy().into_owned();
        medal.write_settings(&json!({ "recorder": { "clipFolder": folder, "multipleAudioTracks": false } }).to_string());
        medal
    }

    pub fn appdata(&self) -> &Path {
        self.dir.path()
    }

    fn store(&self) -> PathBuf {
        self.dir.path().join("Medal").join("store")
    }

    pub fn folder(&self) -> &Path {
        &self.folder
    }

    pub fn write_settings(&self, text: &str) {
        fs::create_dir_all(self.store()).unwrap();
        fs::write(self.store().join("settings.json"), text).unwrap();
    }

    /// Writes `bytes` at `rel` under the capture folder.
    pub fn write_file(&self, rel: &str, bytes: &[u8]) -> PathBuf {
        let path = rel.split('/').fold(self.folder().to_path_buf(), |p, part| p.join(part));
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, bytes).unwrap();
        path
    }

    pub fn clip_path(&self, clip: &ListedClip) -> PathBuf {
        if clip.edit {
            return self.folder().join("Edits").join(clip.file_name);
        }
        self.folder().join("Clips").join(clip.folder).join(clip.file_name)
    }

    /// An edit file Medal's list does not know, in `Edits`.
    pub fn write_edit(&self, file_name: &str, bytes: &[u8]) -> PathBuf {
        self.write_file(&format!("Edits/{file_name}"), bytes)
    }

    pub fn add_game(&self, id: &str, name: &str, alt: Option<&str>) {
        self.games.borrow_mut().push(json!({
            "categoryId": id, "categoryName": name, "alternativeName": alt,
            "slug": name.to_lowercase(), "isGame": true, "unknownField": [1, 2, 3]
        }));
    }

    /// Adds a clip to the list (and its file, if it has one); gives it a uuid.
    pub fn add_clip(&self, mut clip: ListedClip) -> ListedClip {
        let n = self.clips.borrow().len();
        clip.uuid = format!("00000000-0000-4000-8000-{n:012}");
        if clip.file {
            let path = self.clip_path(&clip);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, &clip.bytes).unwrap();
        }
        self.clips.borrow_mut().push(clip.clone());
        clip
    }

    /// An uploaded clip with no `FilePath` at all.
    pub fn add_unlisted_path_cloud_clip(&self) {
        self.extra.borrow_mut().push(json!({ "uuid": "cloud-no-path", "Status": "published", "clipType": "clip" }));
    }

    /// Writes `clips.json` and `game.json` from what was added.
    pub fn write_index(&self) {
        let mut object = Map::new();
        object.insert("lastUpdated".into(), json!(1_796_000_000));
        for clip in self.clips.borrow().iter() {
            let path = self.clip_path(clip);
            // Medal lists the file's size (a file replaced in a test keeps it right).
            let size = fs::metadata(&path).map(|m| m.len()).unwrap_or(clip.bytes.len() as u64);
            object.insert(
                clip.uuid.clone(),
                json!({
                    "uuid": clip.uuid,
                    "FilePath": path,
                    "Size": size,
                    "TimeCreated": clip.created,
                    "duration": 30.0,
                    "GameCategory": clip.category,
                    "GameTitle": format!("{} 12/1/2026 12:00:00 PM", clip.folder),
                    "Content": { "contentTitle": clip.title, "categoryId": clip.category, "tags": [], "privacy": "private" },
                    "Status": clip.status,
                    "clipType": "clip",
                    "origin": "Recorder",
                    "fileSource": "medal",
                    "Deleted": false,
                    "ffmpegMetadata": { "video": { "codec": "h264" } }
                }),
            );
        }
        for (i, extra) in self.extra.borrow().iter().enumerate() {
            object.insert(format!("extra-{i}"), extra.clone());
        }
        self.write_clips_json(&Value::Object(object));
        let games = json!({ "games": *self.games.borrow(), "game": null, "activeGames": [] });
        fs::write(self.store().join("game.json"), games.to_string()).unwrap();
    }

    pub fn write_clips_json(&self, value: &Value) {
        self.write_clips_raw(value.to_string().as_bytes());
    }

    pub fn write_clips_raw(&self, bytes: &[u8]) {
        fs::create_dir_all(self.store()).unwrap();
        fs::write(self.store().join("clips.json"), bytes).unwrap();
    }
}
