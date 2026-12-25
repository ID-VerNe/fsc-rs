//! Bounded single-worker background save service.
//!
//! Offloads image encoding, auto-save filename collision probing, and atomic
//! disk writes off the Win32 shell, preview, and egui Draw UI threads.
//!
//! All jobs execute strictly in FIFO order on a single dedicated worker thread
//! backed by a bounded `sync_channel` (`DEFAULT_CAPACITY = 8`). Serializing
//! jobs on one worker preserves deterministic filename numbering, ordered
//! `LAST_SAVED_PATH` updates, and safe `fsc.db` persistence while bounding RAM
//! usage under rapid burst captures.

use std::path::PathBuf;
use std::sync::mpsc::{self, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

use crate::image::{save_arc_rgba_to_path, RgbaImage};

/// Bounded channel depth for queued save jobs.
pub const DEFAULT_CAPACITY: usize = 8;

type SingleDone = Box<dyn FnOnce(std::io::Result<PathBuf>) + Send>;
type BatchDone = Box<dyn FnOnce(std::io::Result<Vec<PathBuf>>) + Send>;
type CustomTask = Box<dyn FnOnce() + Send>;

enum WorkerMsg {
    Single {
        image: Arc<RgbaImage>,
        path: PathBuf,
        jpeg_quality: Option<u8>,
        on_done: SingleDone,
    },
    Batch {
        items: Vec<(Arc<RgbaImage>, PathBuf)>,
        jpeg_quality: Option<u8>,
        on_done: BatchDone,
    },
    Custom(CustomTask),
}

/// Owned handle to a bounded single-worker background save thread.
pub struct SaveWorker {
    tx: Option<SyncSender<WorkerMsg>>,
    handle: Option<JoinHandle<()>>,
}

impl SaveWorker {
    /// Spawn a new bounded save worker with the given channel capacity.
    pub fn with_capacity(capacity: usize) -> Self {
        let cap = capacity.max(1);
        let (tx, rx) = mpsc::sync_channel::<WorkerMsg>(cap);
        let handle = thread::Builder::new()
            .name("fsc-save-worker".into())
            .spawn(move || {
                while let Ok(msg) = rx.recv() {
                    match msg {
                        WorkerMsg::Single {
                            image,
                            path,
                            jpeg_quality,
                            on_done,
                        } => {
                            let res =
                                save_arc_rgba_to_path(image, &path, jpeg_quality).map(|()| path);
                            on_done(res);
                        }
                        WorkerMsg::Batch {
                            items,
                            jpeg_quality,
                            on_done,
                        } => {
                            let mut written = Vec::with_capacity(items.len());
                            let mut result: std::io::Result<Vec<PathBuf>> = Ok(Vec::new());
                            for (img, path) in items {
                                if let Err(e) = save_arc_rgba_to_path(img, &path, jpeg_quality) {
                                    result = Err(e);
                                    break;
                                }
                                written.push(path);
                            }
                            if result.is_ok() {
                                result = Ok(written);
                            }
                            on_done(result);
                        }
                        WorkerMsg::Custom(task) => task(),
                    }
                }
            })
            .expect("spawn fsc-save-worker thread");
        Self {
            tx: Some(tx),
            handle: Some(handle),
        }
    }

    /// Spawn a new bounded save worker with [`DEFAULT_CAPACITY`] (8).
    pub fn new() -> Self {
        Self::with_capacity(DEFAULT_CAPACITY)
    }

    /// Enqueue a single-image save job. Blocks when the bounded channel is full
    /// (backpressure).
    #[allow(dead_code)]
    pub fn submit_single(
        &self,
        image: Arc<RgbaImage>,
        path: PathBuf,
        jpeg_quality: Option<u8>,
        on_done: impl FnOnce(std::io::Result<PathBuf>) + Send + 'static,
    ) {
        let msg = WorkerMsg::Single {
            image,
            path,
            jpeg_quality,
            on_done: Box::new(on_done),
        };
        if let Some(tx) = self.tx.as_ref() {
            let _ = tx.send(msg);
        }
    }

    /// Enqueue a multi-image batch save job (e.g. Preview Save All).
    #[allow(dead_code)]
    pub fn submit_batch(
        &self,
        items: Vec<(Arc<RgbaImage>, PathBuf)>,
        jpeg_quality: Option<u8>,
        on_done: impl FnOnce(std::io::Result<Vec<PathBuf>>) + Send + 'static,
    ) {
        let msg = WorkerMsg::Batch {
            items,
            jpeg_quality,
            on_done: Box::new(on_done),
        };
        if let Some(tx) = self.tx.as_ref() {
            let _ = tx.send(msg);
        }
    }

    /// Enqueue a custom FIFO task on the save worker (e.g. auto-save filename
    /// probing + disk write).
    #[allow(dead_code)]
    pub fn submit_custom(&self, task: impl FnOnce() + Send + 'static) {
        if let Some(tx) = self.tx.as_ref() {
            let _ = tx.send(WorkerMsg::Custom(Box::new(task)));
        }
    }

    /// Close the channel and wait for all queued jobs to finish in FIFO order.
    pub fn shutdown(mut self) {
        self.tx.take();
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

impl Default for SaveWorker {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for SaveWorker {
    fn drop(&mut self) {
        self.tx.take();
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

// ---------------------------------------------------------------------------
// Process-wide singleton worker
// ---------------------------------------------------------------------------

static GLOBAL_WORKER: Mutex<Option<SaveWorker>> = Mutex::new(None);

fn with_global_sender<F: FnOnce(&SyncSender<WorkerMsg>)>(f: F) {
    let sender = {
        let mut guard = GLOBAL_WORKER
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let worker = guard.get_or_insert_with(SaveWorker::new);
        worker.tx.clone()
    };
    // Send outside the mutex so backpressure on a full channel never blocks
    // other callers from inspecting or shutting down the worker.
    if let Some(tx) = sender {
        f(&tx);
    }
}

/// Submit a single-image save job to the process-wide save worker.
pub fn submit_single(
    image: Arc<RgbaImage>,
    path: PathBuf,
    jpeg_quality: Option<u8>,
    on_done: impl FnOnce(std::io::Result<PathBuf>) + Send + 'static,
) {
    with_global_sender(|tx| {
        let _ = tx.send(WorkerMsg::Single {
            image,
            path,
            jpeg_quality,
            on_done: Box::new(on_done),
        });
    });
}

/// Submit a single-image save job and block until the worker completes it.
/// Used for `FSC_RS_OUT` harness saves that require synchronous completion
/// while preserving FIFO ordering with any queued background saves.
pub fn submit_single_and_wait(
    image: Arc<RgbaImage>,
    path: PathBuf,
    jpeg_quality: Option<u8>,
) -> std::io::Result<PathBuf> {
    let (done_tx, done_rx) = mpsc::sync_channel(1);
    submit_single(image, path, jpeg_quality, move |res| {
        let _ = done_tx.send(res);
    });
    done_rx.recv().unwrap_or_else(|_| {
        Err(std::io::Error::other(
            "save worker exited before completing job",
        ))
    })
}

/// Submit a multi-image batch save job to the process-wide save worker.
pub fn submit_batch(
    items: Vec<(Arc<RgbaImage>, PathBuf)>,
    jpeg_quality: Option<u8>,
    on_done: impl FnOnce(std::io::Result<Vec<PathBuf>>) + Send + 'static,
) {
    with_global_sender(|tx| {
        let _ = tx.send(WorkerMsg::Batch {
            items,
            jpeg_quality,
            on_done: Box::new(on_done),
        });
    });
}

/// Submit a custom FIFO task to the process-wide save worker.
pub fn submit_custom(task: impl FnOnce() + Send + 'static) {
    with_global_sender(|tx| {
        let _ = tx.send(WorkerMsg::Custom(Box::new(task)));
    });
}

/// Drain every queued job on the process-wide save worker and join the worker
/// thread before process exit. Safe to call multiple times (no-op if already
/// shut down or never started).
pub fn drain_and_shutdown() {
    let worker = {
        let mut guard = GLOBAL_WORKER
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.take()
    };
    if let Some(worker) = worker {
        worker.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn worker_shutdown_drains_all_queued_jobs_in_fifo_order() {
        let dir =
            std::env::temp_dir().join(format!("fsc_rs_worker_drain_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp dir");

        let worker = SaveWorker::with_capacity(8);
        let order = Arc::new(Mutex::new(Vec::<usize>::new()));
        let mut paths = Vec::new();

        for i in 0..5 {
            let mut img = RgbaImage::new(4, 4);
            img.put(0, 0, [i as u8 * 40, 100, 200, 255]);
            let path = dir.join(format!("shot_{i}.png"));
            paths.push(path.clone());
            let order_c = Arc::clone(&order);
            worker.submit_single(Arc::new(img), path, None, move |res| {
                res.expect("save must succeed");
                order_c.lock().unwrap().push(i);
            });
        }

        // Shutdown must drain all 5 queued jobs before returning.
        worker.shutdown();

        assert_eq!(*order.lock().unwrap(), vec![0, 1, 2, 3, 4]);
        for p in &paths {
            assert!(p.exists(), "expected drained file at {}", p.display());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn worker_propagates_io_errors_to_callback() {
        let dir =
            std::env::temp_dir().join(format!("fsc_rs_worker_err_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp dir");

        // Saving to a path that is an existing directory must fail and invoke
        // the callback with Err.
        let blocking_dir = dir.join("cannot_overwrite.png");
        std::fs::create_dir_all(&blocking_dir).expect("create blocking dir");

        let worker = SaveWorker::with_capacity(4);
        let err_count = Arc::new(AtomicUsize::new(0));
        let err_count_c = Arc::clone(&err_count);

        let img = Arc::new(RgbaImage::new(2, 2));
        worker.submit_single(img, blocking_dir.clone(), None, move |res| {
            if res.is_err() {
                err_count_c.fetch_add(1, Ordering::SeqCst);
            }
        });

        // Batch error also propagates.
        let batch_err = Arc::new(AtomicUsize::new(0));
        let batch_err_c = Arc::clone(&batch_err);
        worker.submit_batch(
            vec![(Arc::new(RgbaImage::new(0, 0)), dir.join("bad.png"))],
            None,
            move |res| {
                if res.is_err() {
                    batch_err_c.fetch_add(1, Ordering::SeqCst);
                }
            },
        );

        worker.shutdown();
        assert_eq!(err_count.load(Ordering::SeqCst), 1);
        assert_eq!(batch_err.load(Ordering::SeqCst), 1);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
