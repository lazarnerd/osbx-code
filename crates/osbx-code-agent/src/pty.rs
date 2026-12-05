use std::collections::{BTreeMap, HashMap};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result, anyhow};
use bytes::Bytes;
use osbx_code_proto::{AgentToServer, PtyBinaryFrame};
use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};
use tokio::sync::{RwLock, mpsc};
use tracing::{debug, warn};
use uuid::Uuid;

struct PtySession {
    master: Arc<Mutex<Box<dyn MasterPty + Send>>>,
    writer: Arc<Mutex<Box<dyn Write + Send>>>,
    child: Arc<Mutex<Box<dyn Child + Send + Sync>>>,
}

#[derive(Clone)]
pub struct PtyManager {
    sessions: Arc<RwLock<HashMap<Uuid, PtySession>>>,
    default_cwd: PathBuf,
}

impl PtyManager {
    pub fn new(default_cwd: PathBuf) -> Self {
        Self {
            sessions: Arc::new(RwLock::new(HashMap::new())),
            default_cwd,
        }
    }

    pub async fn active_count(&self) -> u32 {
        self.sessions.read().await.len() as u32
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn open(
        &self,
        pty_id: Uuid,
        cwd: &str,
        cols: u16,
        rows: u16,
        shell: Option<&str>,
        env: &BTreeMap<String, String>,
        json_tx: mpsc::Sender<AgentToServer>,
        bin_tx: mpsc::Sender<PtyBinaryFrame>,
    ) -> Result<()> {
        let cols = cols.max(1);
        let rows = rows.max(1);

        let resolved_cwd = resolve_pty_cwd(cwd, &self.default_cwd);
        let resolved_cwd_str = resolved_cwd.to_string_lossy().to_string();
        let shell_cmd = resolve_shell(shell);
        let env_clone = env.clone();

        // Spawn PTY inside spawn_blocking because portable-pty uses synchronous OS calls.
        let (master, writer, mut reader, child) =
            tokio::task::spawn_blocking(move || -> Result<_> {
                let pty_system = native_pty_system();
                let pair = pty_system
                    .openpty(PtySize {
                        rows,
                        cols,
                        pixel_width: 0,
                        pixel_height: 0,
                    })
                    .context("failed to allocate PTY pair")?;

                let mut cmd = CommandBuilder::new(&shell_cmd);
                cmd.cwd(&resolved_cwd);
                cmd.env("TERM", "xterm-256color");
                cmd.env("COLORTERM", "truecolor");
                for (k, v) in &env_clone {
                    cmd.env(k, v);
                }

                let child = pair
                    .slave
                    .spawn_command(cmd)
                    .with_context(|| format!("failed to spawn shell '{shell_cmd}' in PTY"))?;
                drop(pair.slave);

                let reader = pair
                    .master
                    .try_clone_reader()
                    .context("failed to clone PTY reader")?;
                let writer = pair
                    .master
                    .take_writer()
                    .context("failed to acquire PTY writer")?;

                Ok((pair.master, writer, reader, child))
            })
            .await
            .context("PTY spawn task panicked")??;

        let child_arc = Arc::new(Mutex::new(child));
        let session = PtySession {
            master: Arc::new(Mutex::new(master)),
            writer: Arc::new(Mutex::new(writer)),
            child: Arc::clone(&child_arc),
        };

        self.sessions.write().await.insert(pty_id, session);

        let _ = json_tx
            .send(AgentToServer::PtyOpened {
                pty_id,
                cols,
                rows,
                cwd: resolved_cwd_str,
            })
            .await;

        let sessions_ref = Arc::clone(&self.sessions);
        tokio::task::spawn_blocking(move || {
            let mut buf = [0u8; 4096];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        let frame =
                            PtyBinaryFrame::output(pty_id, Bytes::copy_from_slice(&buf[..n]));
                        if bin_tx.blocking_send(frame).is_err() {
                            debug!(%pty_id, "PTY binary output channel closed");
                            break;
                        }
                    }
                    Err(err) => {
                        debug!(%pty_id, "PTY read ended: {err}");
                        break;
                    }
                }
            }

            let exit_code = child_arc
                .lock()
                .ok()
                .and_then(|mut c| c.wait().ok())
                .map(|status| status.exit_code() as i32);

            let _ = json_tx.blocking_send(AgentToServer::PtyClosed {
                pty_id,
                exit_code,
                reason: Some("eof".to_owned()),
            });

            if let Ok(rt) = tokio::runtime::Handle::try_current() {
                rt.spawn(async move {
                    sessions_ref.write().await.remove(&pty_id);
                });
            }
        });

        Ok(())
    }

    pub async fn write_input(&self, pty_id: Uuid, data: Bytes) -> Result<()> {
        let writer = {
            let guard = self.sessions.read().await;
            guard
                .get(&pty_id)
                .map(|s| Arc::clone(&s.writer))
                .ok_or_else(|| anyhow!("unknown PTY session {pty_id}"))?
        };

        tokio::task::spawn_blocking(move || -> Result<()> {
            let mut w = writer
                .lock()
                .map_err(|_| anyhow!("PTY writer mutex poisoned"))?;
            w.write_all(&data)?;
            w.flush()?;
            Ok(())
        })
        .await
        .context("PTY write task panicked")?
    }

    pub async fn resize(&self, pty_id: Uuid, cols: u16, rows: u16) -> Result<()> {
        let master = {
            let guard = self.sessions.read().await;
            guard
                .get(&pty_id)
                .map(|s| Arc::clone(&s.master))
                .ok_or_else(|| anyhow!("unknown PTY session {pty_id}"))?
        };

        let cols = cols.max(1);
        let rows = rows.max(1);

        tokio::task::spawn_blocking(move || -> Result<()> {
            let m = master
                .lock()
                .map_err(|_| anyhow!("PTY master mutex poisoned"))?;
            m.resize(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })?;
            Ok(())
        })
        .await
        .context("PTY resize task panicked")?
    }

    pub async fn close(&self, pty_id: Uuid) {
        if let Some(session) = self.sessions.write().await.remove(&pty_id) {
            let child = session.child;
            let _ = tokio::task::spawn_blocking(move || {
                if let Ok(mut c) = child.lock()
                    && let Err(err) = c.kill()
                {
                    warn!(%pty_id, "failed to kill PTY child: {err}");
                }
            })
            .await;
        }
    }

    pub async fn close_all(&self) {
        let ids: Vec<Uuid> = self.sessions.read().await.keys().copied().collect();
        for id in ids {
            self.close(id).await;
        }
    }
}

fn resolve_pty_cwd(requested: &str, default_cwd: &Path) -> PathBuf {
    let trimmed = requested.trim();
    if !trimmed.is_empty() {
        let candidate = PathBuf::from(trimmed);
        if candidate.is_dir() {
            return candidate;
        }
    }
    if default_cwd.is_dir() {
        return default_cwd.to_path_buf();
    }
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"))
}

fn resolve_shell(requested: Option<&str>) -> String {
    if let Some(sh) = requested
        && !sh.trim().is_empty()
    {
        return sh.trim().to_owned();
    }
    if let Ok(sh) = std::env::var("SHELL")
        && !sh.trim().is_empty()
    {
        return sh;
    }
    if std::path::Path::new("/bin/bash").exists() {
        "/bin/bash".to_owned()
    } else {
        "/bin/sh".to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use tempfile::TempDir;

    #[tokio::test]
    async fn pty_spawns_streams_io_resizes_and_closes_cleanly() {
        let dir = TempDir::new().unwrap();
        let mgr = PtyManager::new(dir.path().to_path_buf());
        let pty_id = Uuid::new_v4();
        let (json_tx, mut json_rx) = mpsc::channel(16);
        let (bin_tx, mut bin_rx) = mpsc::channel(64);

        mgr.open(
            pty_id,
            &dir.path().to_string_lossy(),
            80,
            24,
            Some("/bin/sh"),
            &BTreeMap::new(),
            json_tx,
            bin_tx,
        )
        .await
        .unwrap();

        let opened = tokio::time::timeout(Duration::from_secs(5), json_rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(
            matches!(opened, AgentToServer::PtyOpened { pty_id: id, cols: 80, rows: 24, .. } if id == pty_id)
        );

        mgr.resize(pty_id, 100, 30).await.unwrap();
        mgr.write_input(pty_id, Bytes::from_static(b"echo OSBX_PTY_OK\nexit 0\n"))
            .await
            .unwrap();

        let mut collected = Vec::new();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while tokio::time::Instant::now() < deadline {
            if let Ok(Some(frame)) =
                tokio::time::timeout(Duration::from_millis(300), bin_rx.recv()).await
            {
                assert_eq!(frame.pty_id, pty_id);
                collected.extend_from_slice(&frame.data);
                if String::from_utf8_lossy(&collected).contains("OSBX_PTY_OK") {
                    break;
                }
            }
        }
        assert!(
            String::from_utf8_lossy(&collected).contains("OSBX_PTY_OK"),
            "expected PTY output to contain OSBX_PTY_OK, got: {}",
            String::from_utf8_lossy(&collected)
        );

        let closed = tokio::time::timeout(Duration::from_secs(5), json_rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(closed, AgentToServer::PtyClosed { pty_id: id, .. } if id == pty_id));
    }
}
