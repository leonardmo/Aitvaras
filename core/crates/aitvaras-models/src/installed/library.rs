//! The models on this device, in one folder: `<sha256>.gguf` once it is whole
//! and checked, `.gguf.part` until then, and `<sha256>.json` with what it is,
//! so that a model is still known when no list names it any more.

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use tokio::sync::watch;
use tokio::task::JoinHandle;

use super::download::{DISK_RESERVE, DownloadError, Downloader, Remote, part_of};
use super::pin::{ModelFile, Sha256Hex};
use super::system::{System, for_models};

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum LibraryError {
    #[error("This model needs more memory than this device can give it.")]
    TooLarge { needs: u64, has: u64 },
    #[error("Not enough space on the disk.")]
    DiskFull { needs: u64, free: u64 },
    #[error("This model's description isn't usable.")]
    Invalid,
    #[error("The models' folder can't be used: {0}")]
    Disk(String),
}

impl From<io::Error> for LibraryError {
    fn from(error: io::Error) -> Self {
        LibraryError::Disk(error.to_string())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ModelState {
    /// Also while it waits for another one: they come one at a time. With
    /// all bytes there, it is being checked.
    Downloading {
        done: u64,
    },
    /// Goes on from `done` when the user resumes. `why` is what stopped it,
    /// if they didn't.
    Paused {
        done: u64,
        why: Option<DownloadError>,
    },
    Ready,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Installed {
    pub model: ModelFile,
    pub state: ModelState,
}

#[derive(Debug)]
struct Job {
    stop: watch::Sender<bool>,
    done: watch::Receiver<u64>,
    /// It touches no file any more, and its result is known.
    over: Arc<AtomicBool>,
    task: JoinHandle<()>,
}

impl Job {
    fn runs(&self) -> bool {
        !self.over.load(Ordering::Acquire)
    }
}

#[derive(Debug)]
pub struct Library {
    folder: PathBuf,
    downloader: Downloader,
    system: Arc<dyn System>,
    /// Held while one is started, paused or deleted, so these don't overlap.
    jobs: tokio::sync::Mutex<HashMap<Sha256Hex, Job>>,
    failed: Mutex<HashMap<Sha256Hex, DownloadError>>,
    /// One download at a time.
    turn: tokio::sync::Mutex<()>,
    changed: watch::Sender<()>,
}

impl Library {
    pub fn new(folder: PathBuf, downloader: Downloader, system: Arc<dyn System>) -> Arc<Self> {
        Arc::new(Self {
            folder,
            downloader,
            system,
            jobs: Default::default(),
            failed: Default::default(),
            turn: Default::default(),
            changed: watch::Sender::new(()),
        })
    }

    /// Tells when a model comes, goes or changes its state, but not every
    /// byte of a download.
    pub fn watch(&self) -> watch::Receiver<()> {
        self.changed.subscribe()
    }

    pub fn folder(&self) -> &Path {
        &self.folder
    }

    /// Where the model is once it is whole.
    pub fn path(&self, model: &ModelFile) -> PathBuf {
        self.named(&model.sha256, "gguf")
    }

    fn named(&self, hash: &Sha256Hex, kind: &str) -> PathBuf {
        self.folder.join(format!("{}.{kind}", hash.as_str()))
    }

    fn failed(&self) -> std::sync::MutexGuard<'_, HashMap<Sha256Hex, DownloadError>> {
        self.failed.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether this device has the memory for it.
    pub async fn fits(&self, model: &ModelFile) -> Result<(), LibraryError> {
        let system = self.system.clone();
        let memory = blocking(move || system.memory()).await?;
        // Unknown memory doesn't stop the user.
        let has = memory.map_or(u64::MAX, for_models);
        let needs = model.memory;
        if needs > has {
            return Err(LibraryError::TooLarge { needs, has });
        }
        Ok(())
    }

    /// Starts the download, or goes on with it. What can be known before the
    /// first byte is refused here.
    pub async fn download(self: &Arc<Self>, model: ModelFile) -> Result<(), LibraryError> {
        if !model.is_valid() {
            return Err(LibraryError::Invalid);
        }
        let mut jobs = self.jobs.lock().await;
        // With the whole file there, a job that still counts as running only
        // has to say so: the record is written again below, as after it.
        let whole = length(&self.path(&model)) == model.size;
        if !whole && jobs.get(&model.sha256).is_some_and(Job::runs) {
            return Ok(());
        }
        self.fits(&model).await?;
        let (library, wanted) = (self.clone(), model.clone());
        if blocking(move || library.prepare(&wanted)).await?? {
            // It may not have counted as there without its record.
            self.changed.send_replace(());
            return Ok(());
        }
        self.failed().remove(&model.sha256);
        let (stop, stopping) = watch::channel(false);
        let (progress, done) = watch::channel(length(&part_of(&self.path(&model))));
        let library = self.clone();
        let hash = model.sha256.clone();
        let over = Arc::new(AtomicBool::new(false));
        let now_over = over.clone();
        let task = tokio::spawn(async move {
            let result = library.run(&model, &progress, stopping).await;
            if let Err(error) = result
                && error != DownloadError::Paused
            {
                library.failed().insert(model.sha256.clone(), error);
            }
            // Before the news, so whoever hears it sees the new state.
            now_over.store(true, Ordering::Release);
            library.changed.send_replace(());
        });
        let job = Job {
            stop,
            done,
            over,
            task,
        };
        jobs.insert(hash, job);
        drop(jobs);
        self.changed.send_replace(());
        Ok(())
    }

    /// Writes down what the model is. True if it is there already. Blocks.
    fn prepare(&self, model: &ModelFile) -> Result<bool, LibraryError> {
        create_private(&self.folder)?;
        let whole = self.path(model);
        if length(&whole) == model.size {
            // Its record may be broken, or have another name for it.
            self.record(model)?;
            return Ok(true);
        }
        let _ = std::fs::remove_file(&whole);
        let there = length(&part_of(&whole)).min(model.size);
        let needs = (model.size - there).saturating_add(DISK_RESERVE);
        let free = self.system.free_disk(&self.folder)?;
        if free < needs {
            return Err(LibraryError::DiskFull { needs, free });
        }
        self.record(model)?;
        Ok(false)
    }

    fn record(&self, model: &ModelFile) -> Result<(), LibraryError> {
        let record = self.named(&model.sha256, "json");
        let new = part_of(&record);
        let text = serde_json::to_vec_pretty(model).map_err(|_| LibraryError::Invalid)?;
        std::fs::write(&new, text)?;
        std::fs::rename(&new, &record)?;
        Ok(())
    }

    async fn run(
        &self,
        model: &ModelFile,
        done: &watch::Sender<u64>,
        mut stop: watch::Receiver<bool>,
    ) -> Result<(), DownloadError> {
        let _turn = tokio::select! {
            biased;
            _ = stop.wait_for(|stop| *stop) => return Err(DownloadError::Paused),
            turn = self.turn.lock() => turn,
        };
        let remote = Remote {
            url: self.downloader.model_url(model),
            size: model.size,
            sha256: model.sha256.clone(),
        };
        let to = self.path(model);
        self.downloader
            .fetch(&remote, &to, self.system.as_ref(), done, stop)
            .await
    }

    /// Stops the download; what is there stays.
    pub async fn pause(&self, model: &Sha256Hex) {
        pause(&mut *self.jobs.lock().await, model).await;
    }

    /// Deletes the model and whatever a download left. The caller knows that
    /// the engine isn't running it.
    pub async fn delete(&self, model: &Sha256Hex) -> Result<(), LibraryError> {
        // Held, so no download starts before the files are gone.
        let mut jobs = self.jobs.lock().await;
        pause(&mut jobs, model).await;
        let whole = self.named(model, "gguf");
        let files = [part_of(&whole), whole, self.named(model, "json")];
        blocking(move || {
            for file in files {
                match std::fs::remove_file(file) {
                    Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
                    _ => {}
                }
            }
            Ok(())
        })
        .await??;
        self.failed().remove(model);
        self.changed.send_replace(());
        Ok(())
    }

    /// Every model that is here or was started, by name.
    pub async fn list(&self) -> Result<Vec<Installed>, LibraryError> {
        let folder = self.folder.clone();
        let models = blocking(move || records(&folder)).await??;
        let jobs = self.jobs.lock().await;
        let mut list: Vec<Installed> = models
            .into_iter()
            .map(|model| {
                let whole = self.path(&model);
                let job = jobs.get(&model.sha256);
                let state = if length(&whole) == model.size {
                    ModelState::Ready
                } else if let Some(job) = job.filter(|job| job.runs()) {
                    let done = *job.done.borrow();
                    ModelState::Downloading { done }
                } else {
                    ModelState::Paused {
                        done: length(&part_of(&whole)),
                        why: self.failed().get(&model.sha256).cloned(),
                    }
                };
                Installed { model, state }
            })
            .collect();
        list.sort_by(|a, b| (&a.model.name, &a.model.id).cmp(&(&b.model.name, &b.model.id)));
        Ok(list)
    }

    /// The model called `id`, if it is ready to run.
    pub async fn ready(&self, id: &str) -> Result<Option<ModelFile>, LibraryError> {
        let found = self.list().await?.into_iter();
        Ok(found
            .filter(|one| one.state == ModelState::Ready)
            .map(|one| one.model)
            .find(|model| model.id == id))
    }
}

/// The caller has the jobs' lock until the task has let go of its file, so
/// that the next download doesn't write to it too.
async fn pause(jobs: &mut HashMap<Sha256Hex, Job>, model: &Sha256Hex) {
    if let Some(job) = jobs.get_mut(model) {
        job.stop.send_replace(true);
        let _ = (&mut job.task).await;
        jobs.remove(model);
    }
}

fn length(file: &Path) -> u64 {
    std::fs::symlink_metadata(file).map_or(0, |meta| meta.len())
}

/// Creates a folder only this user can open.
pub(super) fn create_private(folder: &Path) -> io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(folder)
}

/// What the folder's records say; one that is broken or belongs to another
/// file is left out.
fn records(folder: &Path) -> io::Result<Vec<ModelFile>> {
    let entries = match std::fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut found = Vec::new();
    for entry in entries {
        let path = entry?.path();
        if path.extension().is_none_or(|kind| kind != "json") {
            continue;
        }
        let model = std::fs::read(&path)
            .ok()
            .and_then(|text| serde_json::from_slice::<ModelFile>(&text).ok())
            .filter(ModelFile::is_valid)
            .filter(|model| {
                path.file_stem()
                    .is_some_and(|name| name == model.sha256.as_str())
            });
        found.extend(model);
    }
    Ok(found)
}

pub(super) async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> io::Result<T> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(io::Error::other)
}
