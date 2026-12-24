//! The speech models on disk, and their host. A file counts as installed only once its checksum matched and the engine
//! has loaded it, so a broken download never replaces a working model.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

pub const VOICE_DETECTOR: &str = "silero_vad.onnx";
/// Tells voices apart, for meetings.
pub const VOICE_PRINTS: &str = "voxceleb_resnet34_LM.onnx";
/// Always the same version, unlike the speech models: how alike two voices must be depends on it.
const VOICE_PRINTS_FROM: &str = "Wespeaker/wespeaker-voxceleb-resnet34-LM/resolve/f0c48c298fd835726c27956a5d617bad7115627e/";

pub fn voice_prints() -> HostFile {
    HostFile { size: 26_530_309, sha256: "7bb2f06e9df17cdf1ef14ee8a15ab08ed28e8d0ef5054ee135741560df2ec068".into() }
}
const HOST: &str = "https://huggingface.co/";
const REPOSITORY: &str = "TelegramMessenger/TinyASR";
/// A slow download may take as long as it needs, a stalled one not.
const STALL_LIMIT: Duration = Duration::from_secs(30);

#[derive(Debug)]
pub enum Problem {
    Network(String),
    Disk(io::Error),
    /// The engine can't read the model: it needs a newer app.
    Unreadable(String),
}

impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Problem::Network(s) => write!(f, "network: {s}"),
            Problem::Disk(e) => write!(f, "disk: {e}"),
            Problem::Unreadable(s) => write!(f, "unreadable: {s}"),
        }
    }
}

impl From<io::Error> for Problem {
    fn from(e: io::Error) -> Problem {
        Problem::Disk(e)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct HostFile {
    pub size: u64,
    pub sha256: String,
}

/// Where models come from; tests give one in memory.
pub trait Host: Send + Sync {
    /// The files by name, without ".gz".
    fn list(&self) -> Result<BTreeMap<String, HostFile>, Problem>;
    /// The packed file.
    fn open(&self, file: &str) -> Result<Box<dyn Read>, Problem>;
    /// `VOICE_PRINTS`, which is not packed.
    fn open_voice_prints(&self) -> Result<Box<dyn Read>, Problem>;
}

pub struct HuggingFace;

/// For all connections.
pub(crate) fn session() -> &'static attohttpc::Session {
    static SESSION: LazyLock<attohttpc::Session> = LazyLock::new(|| {
        let mut session = attohttpc::Session::new();
        // The system's own certificates. attohttpc does not load them in the build we use, and would refuse to
        // connect because of one that it can't read, which many systems have.
        for certificate in rustls_native_certs::load_native_certs().certs {
            if webpki::anchor_from_trusted_cert(&certificate).is_ok() {
                session.add_root_certificate(certificate);
            }
        }
        session
    });
    &SESSION
}

impl HuggingFace {
    fn get(address: String) -> Result<attohttpc::Response, Problem> {
        session()
            .get(address)
            .connect_timeout(STALL_LIMIT)
            .read_timeout(STALL_LIMIT)
            .send()
            .and_then(|r| r.error_for_status())
            .map_err(|e| Problem::Network(e.to_string()))
    }
}

impl Host for HuggingFace {
    fn list(&self) -> Result<BTreeMap<String, HostFile>, Problem> {
        #[derive(Deserialize)]
        struct Entry {
            path: String,
            size: u64,
            lfs: Option<Lfs>,
        }
        #[derive(Deserialize)]
        struct Lfs {
            oid: String,
        }
        let text = Self::get(format!("{HOST}api/models/{REPOSITORY}/tree/main/models"))?.text().map_err(|e| Problem::Network(e.to_string()))?;
        let entries: Vec<Entry> = serde_json::from_str(&text).map_err(|e| Problem::Network(e.to_string()))?;
        Ok(entries
            .into_iter()
            .filter_map(|e| {
                let name = e.path.rsplit('/').next()?.strip_suffix(".gz")?.to_string();
                Some((name, HostFile { size: e.size, sha256: e.lfs?.oid }))
            })
            .collect())
    }

    fn open(&self, file: &str) -> Result<Box<dyn Read>, Problem> {
        Ok(Box::new(Self::get(format!("{HOST}{REPOSITORY}/resolve/main/models/{file}.gz"))?))
    }

    fn open_voice_prints(&self) -> Result<Box<dyn Read>, Problem> {
        Ok(Box::new(Self::get(format!("{HOST}{VOICE_PRINTS_FROM}{VOICE_PRINTS}"))?))
    }
}

#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
struct Manifest {
    /// Checksum of the download each installed file came from.
    installed: BTreeMap<String, String>,
    /// Checksums of downloads this engine could not read, so they are not fetched daily.
    unreadable: BTreeMap<String, String>,
}

#[derive(Debug, Default, PartialEq)]
pub struct Updated {
    /// Files that were replaced.
    pub files: Vec<String>,
    /// Whether a newer model exists that this version of the engine cannot read.
    pub needs_newer_app: bool,
}

type Verify = Box<dyn Fn(&Path, &Path) -> Result<(), String> + Send + Sync>;

pub struct ModelStore {
    host: Box<dyn Host>,
    folder: PathBuf,
    /// Has the engine load a model with a voice detector.
    verify: Verify,
    one_at_a_time: Mutex<()>,
    manifest: Mutex<Manifest>,
}

impl ModelStore {
    pub fn new(host: Box<dyn Host>, folder: PathBuf, verify: Verify) -> ModelStore {
        // Unreadable: start again. The models are downloaded once more.
        let manifest = fs::read(folder.join("models.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        ModelStore { host, folder, verify, one_at_a_time: Mutex::new(()), manifest: Mutex::new(manifest) }
    }

    pub fn path_of(&self, file: &str) -> PathBuf {
        self.folder.join(file)
    }

    fn is_present(&self, file: &str) -> bool {
        self.manifest.lock().unwrap().installed.contains_key(file) && self.path_of(file).exists()
    }

    pub fn is_installed(&self, file: &str) -> bool {
        self.is_present(file) && self.is_present(VOICE_DETECTOR)
    }

    /// Forgets a model that turned out to be damaged, so that it is downloaded again.
    pub fn forget(&self, file: &str) {
        let _ = self.change(|m| {
            m.installed.remove(file);
        });
    }

    /// Downloads a model, with the voice detector if that is missing too. Progress is in bytes, of a total.
    pub fn install(&self, file: &str, progress: &dyn Fn(u64, u64)) -> Result<(), Problem> {
        let _turn = self.one_at_a_time.lock().unwrap();
        if self.is_installed(file) {
            return Ok(());
        }
        let host = self.host.list()?;
        let mut needed = vec![file];
        if !self.is_present(VOICE_DETECTOR) {
            needed.push(VOICE_DETECTOR);
        }
        self.fetch(&needed, file, &host, progress)
    }

    pub fn has_voice_prints(&self, wanted: &HostFile) -> bool {
        self.is_present(VOICE_PRINTS) && self.manifest.lock().unwrap().installed.get(VOICE_PRINTS) == Some(&wanted.sha256)
    }

    /// Downloads the model for voices. `verify` has it loaded.
    pub fn install_voice_prints(&self, wanted: &HostFile, verify: &dyn Fn(&Path) -> Result<(), String>, progress: &dyn Fn(u64, u64)) -> Result<(), Problem> {
        let _turn = self.one_at_a_time.lock().unwrap();
        if self.has_voice_prints(wanted) {
            return Ok(());
        }
        fs::create_dir_all(&self.folder)?;
        let staged = self.staged(VOICE_PRINTS);
        let result = self.host.open_voice_prints().and_then(|from| {
            receive(from, &staged, VOICE_PRINTS, wanted, &|done| progress(done, wanted.size))?;
            verify(&staged).map_err(Problem::Unreadable)?;
            replace(&staged, &self.path_of(VOICE_PRINTS))?;
            Ok(self.change(|m| drop(m.installed.insert(VOICE_PRINTS.into(), wanted.sha256.clone())))?)
        });
        let _ = fs::remove_file(staged);
        result
    }

    /// Replaces every installed file that has changed on the host.
    pub fn update(&self) -> Result<Updated, Problem> {
        let _turn = self.one_at_a_time.lock().unwrap();
        let installed: Vec<String> = self.manifest.lock().unwrap().installed.keys().cloned().collect();
        let mut files: Vec<String> = installed.into_iter().filter(|f| f != VOICE_DETECTOR && f != VOICE_PRINTS && self.path_of(f).exists()).collect();
        let mut result = Updated::default();
        let Some(any_model) = files.first().cloned() else { return Ok(result) };
        files.push(VOICE_DETECTOR.to_string());

        let host = self.host.list()?;
        for file in files {
            let Some(latest) = host.get(&file) else { continue };
            {
                let manifest = self.manifest.lock().unwrap();
                if manifest.installed.get(&file) == Some(&latest.sha256) {
                    continue;
                }
                if manifest.unreadable.get(&file) == Some(&latest.sha256) {
                    result.needs_newer_app = true;
                    continue;
                }
            }
            let model = if file == VOICE_DETECTOR { &any_model } else { &file };
            match self.fetch(&[&file], model, &host, &|_, _| {}) {
                Ok(()) => result.files.push(file),
                Err(Problem::Unreadable(_)) => result.needs_newer_app = true,
                Err(problem) => return Err(problem),
            }
        }
        Ok(result)
    }

    fn staged(&self, file: &str) -> PathBuf {
        self.folder.join(format!("{file}.new"))
    }

    /// Downloads files, has the engine load `model` with them, and then puts them in place together.
    fn fetch(&self, files: &[&str], model: &str, host: &BTreeMap<String, HostFile>, progress: &dyn Fn(u64, u64)) -> Result<(), Problem> {
        fs::create_dir_all(&self.folder)?;
        let result = self.fetch_staged(files, model, host, progress);
        for file in files {
            let _ = fs::remove_file(self.staged(file));
            let _ = fs::remove_file(self.folder.join(format!("{file}.new.gz")));
        }
        result
    }

    fn fetch_staged(&self, files: &[&str], model: &str, host: &BTreeMap<String, HostFile>, progress: &dyn Fn(u64, u64)) -> Result<(), Problem> {
        let sources =
            files.iter().map(|f| host.get(*f).ok_or_else(|| Problem::Network(format!("the model host no longer has {f}")))).collect::<Result<Vec<_>, _>>()?;
        let total = sources.iter().map(|s| s.size).sum();
        let mut before = 0;
        for (file, source) in files.iter().zip(&sources) {
            self.download(file, source, &|done| progress(before + done, total))?;
            before += source.size;
        }

        let best = |file: &str| if files.contains(&file) { self.staged(file) } else { self.path_of(file) };
        if let Err(reason) = (self.verify)(&best(model), &best(VOICE_DETECTOR)) {
            self.change(|m| {
                for (file, source) in files.iter().zip(&sources) {
                    m.unreadable.insert(file.to_string(), source.sha256.clone());
                }
            })?;
            return Err(Problem::Unreadable(reason));
        }

        for file in files {
            replace(&self.staged(file), &self.path_of(file))?;
        }
        self.change(|m| {
            for (file, source) in files.iter().zip(&sources) {
                m.installed.insert(file.to_string(), source.sha256.clone());
                m.unreadable.remove(*file);
            }
        })?;
        Ok(())
    }

    /// Downloads, checks and unpacks one file.
    fn download(&self, file: &str, source: &HostFile, progress: &dyn Fn(u64)) -> Result<(), Problem> {
        let packed = self.folder.join(format!("{file}.new.gz"));
        receive(self.host.open(file)?, &packed, file, source, progress)?;
        let mut unpacked = File::create(self.staged(file))?;
        io::copy(&mut flate2::read::GzDecoder::new(io::BufReader::new(File::open(&packed)?)), &mut unpacked)?;
        Ok(())
    }

    fn change(&self, change: impl FnOnce(&mut Manifest)) -> io::Result<()> {
        let mut manifest = self.manifest.lock().unwrap();
        change(&mut manifest);
        save(&self.folder.join("models.json"), &serde_json::to_vec(&*manifest)?)
    }
}

/// Downloads a file, and fails if it is not the one that was wanted.
fn receive(mut from: Box<dyn Read>, to: &Path, name: &str, wanted: &HostFile, progress: &dyn Fn(u64)) -> Result<(), Problem> {
    let mut to = File::create(to)?;
    let mut hash = Sha256::new();
    let mut buffer = vec![0; 1 << 16];
    let mut done = 0;
    loop {
        let n = from.read(&mut buffer).map_err(|e| Problem::Network(e.to_string()))?;
        if n == 0 {
            break;
        }
        hash.update(&buffer[..n]);
        to.write_all(&buffer[..n])?;
        done += n as u64;
        progress(done);
    }
    let sum: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if !sum.eq_ignore_ascii_case(&wanted.sha256) {
        return Err(Problem::Network(format!("the download of {name} was damaged")));
    }
    Ok(())
}

/// Writes a small file so that a crash leaves either the old or the new one.
pub fn save(path: &Path, content: &[u8]) -> io::Result<()> {
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    let new = path.with_extension("new");
    let result = fs::write(&new, content).and_then(|()| fs::rename(&new, path));
    if result.is_err() {
        let _ = fs::remove_file(new);
    }
    result
}

/// On Windows the old file can be open for a moment while the engine loads it.
fn replace(from: &Path, to: &Path) -> io::Result<()> {
    for _ in 0..10 {
        if fs::rename(from, to).is_ok() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(300));
    }
    fs::rename(from, to)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    #[ignore = "needs the internet"]
    fn reaches_the_real_host() {
        let files = HuggingFace.list().unwrap();
        assert!(files.contains_key(PERSIAN) && files.contains_key(ENGLISH) && files.contains_key(VOICE_DETECTOR), "{:?}", files.keys());
    }

    #[test]
    #[ignore = "downloads 27 MB"]
    fn downloads_the_real_voice_prints() {
        let folder = tempfile::tempdir().unwrap();
        let store = ModelStore::new(Box::new(HuggingFace), folder.path().into(), Box::new(|_, _| Ok(())));
        let verify = |path: &Path| crate::voiceprint::VoicePrinter::load(path).map(drop);
        store.install_voice_prints(&voice_prints(), &verify, &|_, _| {}).unwrap();
        assert!(store.has_voice_prints(&voice_prints()));
    }

    const PERSIAN: &str = "fa.tzf";
    const ENGLISH: &str = "en-ru-uk.tzf";

    struct State {
        files: BTreeMap<String, String>,
        downloads: Vec<String>,
        offline: bool,
        damaged: bool,
        verified: Vec<String>,
        unreadable: Option<String>,
    }

    /// A model host in memory.
    struct Memory(Arc<Mutex<State>>);

    fn pack(text: &str) -> Vec<u8> {
        let mut gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        gzip.write_all(text.as_bytes()).unwrap();
        gzip.finish().unwrap()
    }

    impl Host for Memory {
        fn list(&self) -> Result<BTreeMap<String, HostFile>, Problem> {
            let state = self.0.lock().unwrap();
            if state.offline {
                return Err(Problem::Network("offline".into()));
            }
            let describe = |text: &String| {
                let packed = pack(text);
                HostFile { size: packed.len() as u64, sha256: Sha256::digest(&packed).iter().map(|b| format!("{b:02X}")).collect() }
            };
            Ok(state.files.iter().map(|(f, text)| (f.clone(), describe(text))).collect())
        }

        fn open(&self, file: &str) -> Result<Box<dyn Read>, Problem> {
            let mut state = self.0.lock().unwrap();
            state.downloads.push(file.to_string());
            let text = if state.damaged { "garbage".to_string() } else { state.files[file].clone() };
            Ok(Box::new(io::Cursor::new(pack(&text))))
        }

        fn open_voice_prints(&self) -> Result<Box<dyn Read>, Problem> {
            let mut state = self.0.lock().unwrap();
            state.downloads.push(VOICE_PRINTS.to_string());
            Ok(Box::new(io::Cursor::new(if state.damaged { "garbage" } else { "voices" })))
        }
    }

    struct Fixture {
        folder: tempfile::TempDir,
        state: Arc<Mutex<State>>,
    }

    impl Fixture {
        fn new() -> Fixture {
            let files = [(PERSIAN, "persian 1"), (ENGLISH, "english 1"), (VOICE_DETECTOR, "vad 1")];
            let files = files.iter().map(|(f, t)| (f.to_string(), t.to_string())).collect();
            let state = State { files, downloads: vec![], offline: false, damaged: false, verified: vec![], unreadable: None };
            Fixture { folder: tempfile::tempdir().unwrap(), state: Arc::new(Mutex::new(state)) }
        }

        fn store(&self) -> ModelStore {
            let state = self.state.clone();
            let verify = move |model: &Path, detector: &Path| {
                let text = format!("{} + {}", fs::read_to_string(model).unwrap(), fs::read_to_string(detector).unwrap());
                let mut state = state.lock().unwrap();
                let refused = state.unreadable.as_ref().is_some_and(|u| text.contains(u));
                state.verified.push(text);
                if refused { Err("unknown format".into()) } else { Ok(()) }
            };
            ModelStore::new(Box::new(Memory(self.state.clone())), self.folder.path().into(), Box::new(verify))
        }

        fn publish(&self, file: &str, text: &str) {
            let mut state = self.state.lock().unwrap();
            state.files.insert(file.into(), text.into());
            state.downloads.clear();
        }

        fn read(&self, file: &str) -> String {
            fs::read_to_string(self.folder.path().join(file)).unwrap()
        }

        fn downloads(&self) -> Vec<String> {
            self.state.lock().unwrap().downloads.clone()
        }

        fn assert_no_leftovers(&self) {
            for entry in fs::read_dir(self.folder.path()).unwrap() {
                let name = entry.unwrap().file_name().into_string().unwrap();
                assert!(!name.ends_with(".new") && !name.ends_with(".gz"), "{name}");
            }
        }
    }

    fn install(store: &ModelStore, file: &str) -> Result<(), Problem> {
        store.install(file, &|_, _| {})
    }

    #[test]
    fn installs_voice_prints_and_leaves_them_alone() {
        let fixture = Fixture::new();
        let store = fixture.store();
        let wanted = HostFile { size: 6, sha256: Sha256::digest("voices").iter().map(|b| format!("{b:02x}")).collect() };
        let get = |verify: &dyn Fn(&Path) -> Result<(), String>| store.install_voice_prints(&wanted, verify, &|_, _| {});
        fixture.state.lock().unwrap().damaged = true;
        assert!(matches!(get(&|_| Ok(())), Err(Problem::Network(_))));
        fixture.state.lock().unwrap().damaged = false;
        assert!(matches!(get(&|_| Err("bad".into())), Err(Problem::Unreadable(_))));
        assert!(!store.has_voice_prints(&wanted));
        fixture.assert_no_leftovers();
        get(&|_| Ok(())).unwrap();
        get(&|_| Ok(())).unwrap();
        assert_eq!((fixture.read(VOICE_PRINTS), fixture.downloads().len()), ("voices".into(), 3));
        assert!(store.has_voice_prints(&wanted));
        assert_eq!(store.update().unwrap(), Updated::default(), "they are not a speech model");
        install(&store, ENGLISH).unwrap();
        fixture.publish(VOICE_DETECTOR, "vad 2");
        assert_eq!(store.update().unwrap().files, [VOICE_DETECTOR]);
        assert!(fixture.store().has_voice_prints(&wanted), "also after a new start");
        assert!(!store.has_voice_prints(&HostFile { size: 6, sha256: "another version".into() }));
    }

    #[test]
    fn installs_a_model_with_the_voice_detector_once() {
        let f = Fixture::new();
        let store = f.store();
        assert!(!store.is_installed(PERSIAN));
        let last = Mutex::new((0, 1));
        store.install(PERSIAN, &|done, total| *last.lock().unwrap() = (done, total)).unwrap();
        install(&store, ENGLISH).unwrap();
        let (done, total) = *last.lock().unwrap();
        assert_eq!(done, total);
        assert!(store.is_installed(PERSIAN) && store.is_installed(ENGLISH));
        assert_eq!(f.read(PERSIAN), "persian 1");
        assert_eq!(f.downloads(), [PERSIAN, VOICE_DETECTOR, ENGLISH]);
        assert_eq!(f.state.lock().unwrap().verified, ["persian 1 + vad 1", "english 1 + vad 1"]);
        assert!(f.store().is_installed(PERSIAN), "known after a restart");
        f.assert_no_leftovers();
    }

    #[test]
    fn refuses_a_damaged_download() {
        let f = Fixture::new();
        f.state.lock().unwrap().damaged = true;
        let store = f.store();
        assert!(matches!(install(&store, PERSIAN), Err(Problem::Network(_))));
        assert!(!store.is_installed(PERSIAN));
        assert!(f.state.lock().unwrap().verified.is_empty());
        f.assert_no_leftovers();

        f.state.lock().unwrap().damaged = false;
        install(&store, PERSIAN).unwrap();
        assert!(store.is_installed(PERSIAN), "a retry works");
    }

    #[test]
    fn updates_only_what_changed() {
        let f = Fixture::new();
        let store = f.store();
        install(&store, PERSIAN).unwrap();
        install(&store, ENGLISH).unwrap();
        assert_eq!(store.update().unwrap(), Updated::default());

        f.publish(PERSIAN, "persian 2");
        assert_eq!(store.update().unwrap().files, [PERSIAN]);
        assert_eq!(f.downloads(), [PERSIAN]);
        assert_eq!((f.read(PERSIAN), f.read(ENGLISH)), ("persian 2".into(), "english 1".into()));
        assert_eq!(store.update().unwrap(), Updated::default());
    }

    #[test]
    fn keeps_the_old_model_when_the_engine_cannot_read_the_new_one() {
        let f = Fixture::new();
        let store = f.store();
        install(&store, PERSIAN).unwrap();
        f.publish(PERSIAN, "persian 2");
        f.state.lock().unwrap().unreadable = Some("persian 2".into());

        assert!(store.update().unwrap().needs_newer_app);
        assert!(f.store().update().unwrap().needs_newer_app);
        assert_eq!(f.downloads().len(), 1, "not downloaded again every day");
        assert_eq!(f.read(PERSIAN), "persian 1");
        assert!(store.is_installed(PERSIAN));

        f.publish(PERSIAN, "persian 3");
        assert_eq!(store.update().unwrap().files, [PERSIAN]);
    }

    #[test]
    fn keeps_working_offline() {
        let f = Fixture::new();
        let store = f.store();
        install(&store, PERSIAN).unwrap();
        f.state.lock().unwrap().offline = true;
        assert!(matches!(store.update(), Err(Problem::Network(_))));
        assert!(store.is_installed(PERSIAN));
    }

    #[test]
    fn does_not_ask_the_host_before_anything_is_installed() {
        let f = Fixture::new();
        f.state.lock().unwrap().offline = true;
        assert_eq!(f.store().update().unwrap(), Updated::default());
    }

    #[test]
    fn downloads_a_forgotten_model_again() {
        let f = Fixture::new();
        let store = f.store();
        install(&store, PERSIAN).unwrap();
        store.forget(PERSIAN);
        assert!(!store.is_installed(PERSIAN));
        install(&store, PERSIAN).unwrap();
        assert!(store.is_installed(PERSIAN));
    }

    #[test]
    fn reads_a_list_written_earlier() {
        let f = Fixture::new();
        fs::write(f.folder.path().join("models.json"), r#"{"Installed":{"fa.tzf":"a","silero_vad.onnx":"b"},"Unreadable":{}}"#).unwrap();
        fs::write(f.folder.path().join(PERSIAN), "x").unwrap();
        fs::write(f.folder.path().join(VOICE_DETECTOR), "x").unwrap();
        assert!(f.store().is_installed(PERSIAN));
    }
}
