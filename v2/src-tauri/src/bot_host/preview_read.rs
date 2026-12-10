//! An expired IPC must release the frontend, not become an unbounded
//! queue of blocking work. The actual operation retains the lease.
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::Duration,
};

#[derive(Default)]
pub(super) struct PreviewRead(Arc<AtomicBool>);

struct Lease(Arc<AtomicBool>);

impl PreviewRead {
    fn acquire(&self) -> Result<Lease, String> {
        self.0
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| "上一次预览读取仍在处理".to_string())?;
        Ok(Lease(Arc::clone(&self.0)))
    }

    pub(super) async fn run<T: Send + 'static>(
        &self,
        read: impl FnOnce() -> T + Send + 'static,
    ) -> Result<T, String> {
        self.run_with_timeout(read, Duration::from_millis(1500))
            .await
    }

    async fn run_with_timeout<T: Send + 'static>(
        &self,
        read: impl FnOnce() -> T + Send + 'static,
        deadline: Duration,
    ) -> Result<T, String> {
        let lease = self.acquire()?;
        let request = tauri::async_runtime::spawn_blocking(move || {
            let _lease = lease;
            read()
        });
        match tokio::time::timeout(deadline, request).await {
            Ok(result) => result.map_err(|err| format!("预览读取失败：{err}")),
            Err(_) => Err("预览读取超时".to_string()),
        }
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timeout_unblocks_ipc_without_starting_another_physical_read() {
        let gate = PreviewRead::default();
        let (release, wait) = std::sync::mpsc::channel();
        tauri::async_runtime::block_on(async {
            let expired = gate
                .run_with_timeout(
                    move || wait.recv_timeout(Duration::from_secs(2)).unwrap(),
                    Duration::from_millis(30),
                )
                .await;
            assert_eq!(expired.unwrap_err(), "预览读取超时");
            assert_eq!(
                gate.run(|| -> () { panic!("must not enqueue another read") })
                    .await
                    .unwrap_err(),
                "上一次预览读取仍在处理",
            );
            release.send(()).unwrap();
            tokio::time::timeout(Duration::from_secs(2), async {
                while gate.0.load(Ordering::Acquire) {
                    tokio::time::sleep(Duration::from_millis(2)).await;
                }
            })
            .await
            .unwrap();
            assert_eq!(gate.run(|| 42).await.unwrap(), 42);
        });
    }
}
