use std::io::{BufRead, BufReader, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

pub struct SerialWorker {
    cmd_tx: SyncSender<String>,
    connected: Arc<AtomicBool>,
}

impl SerialWorker {
    /// Open port and spawn reader + writer threads.
    /// Returns (worker, log_rx) on success.
    pub fn connect(port: &str, baud: u32) -> Result<(Self, Receiver<String>), String> {
        let serial = serialport::new(port, baud)
            .timeout(Duration::from_millis(100))
            .open()
            .map_err(|e| e.to_string())?;

        let (log_tx, log_rx) = mpsc::sync_channel::<String>(256);
        let (cmd_tx, cmd_rx) = mpsc::sync_channel::<String>(64);

        let connected = Arc::new(AtomicBool::new(true));
        let connected_r = connected.clone();
        let connected_w = connected.clone();

        let log_tx_r = log_tx.clone();

        // Reader thread
        let serial_r = serial.try_clone().map_err(|e| e.to_string())?;
        thread::spawn(move || {
            let mut reader = BufReader::new(serial_r);
            let mut line = String::new();
            loop {
                if !connected_r.load(Ordering::Relaxed) {
                    break;
                }
                line.clear();
                match reader.read_line(&mut line) {
                    Ok(0) => {
                        connected_r.store(false, Ordering::Relaxed);
                        let _ = log_tx_r.try_send("[reader] port closed".to_string());
                        break;
                    }
                    Ok(_) => {
                        let s = line.trim_end_matches(|c| c == '\r' || c == '\n').to_string();
                        if !s.is_empty() {
                            let _ = log_tx_r.try_send(s);
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::TimedOut => {}
                    Err(e) => {
                        connected_r.store(false, Ordering::Relaxed);
                        let _ = log_tx_r.try_send(format!("[reader error] {}", e));
                        break;
                    }
                }
            }
        });

        // Writer thread
        let mut serial_w = serial;
        thread::spawn(move || loop {
            match cmd_rx.recv_timeout(Duration::from_millis(100)) {
                Ok(mut line) => {
                    if !line.ends_with('\n') {
                        line.push('\n');
                    }
                    if serial_w.write_all(line.as_bytes()).is_err() {
                        connected_w.store(false, Ordering::Relaxed);
                        break;
                    }
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if !connected_w.load(Ordering::Relaxed) {
                        break;
                    }
                }
            }
        });

        Ok((Self { cmd_tx, connected }, log_rx))
    }

    pub fn is_connected(&self) -> bool {
        self.connected.load(Ordering::Relaxed)
    }

    pub fn disconnect(&mut self) {
        self.connected.store(false, Ordering::Relaxed);
        // Dropping cmd_tx causes the writer thread to exit on next recv
    }

    pub fn send_line(&self, line: &str) {
        let _ = self.cmd_tx.try_send(line.to_string());
    }
}

pub fn list_ports() -> Vec<String> {
    serialport::available_ports()
        .unwrap_or_default()
        .into_iter()
        .map(|p| p.port_name)
        .collect()
}
