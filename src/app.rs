use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use egui::{ScrollArea, TextStyle, Ui};

use crate::serial::{list_ports, SerialWorker};
use crate::state::AppState;

pub struct App {
    // Serial
    worker: Option<SerialWorker>,
    log_rx: Option<Receiver<String>>,

    // Connection UI
    port_list: Vec<String>,
    selected_port: String,
    baud: u32,

    // Channel control (1-based UI)
    ch_disp: usize,
    freq_str: String,
    amp: f32,
    soft_mute: bool,
    last_amp_send: Instant,

    // Global amplitude
    amp_all: f32,

    // HW mute manual
    amp_ic_sel: usize,

    // Auto toggle
    auto_enabled: bool,
    auto_period_s: f64,
    auto_state: u8,
    auto_last_tick: Instant,

    // State
    state: AppState,

    // Log
    log_lines: Vec<String>,
}

impl App {
    pub fn new() -> Self {
        let mut port_list = list_ports();
        let selected_port = port_list.first().cloned().unwrap_or_default();
        if port_list.is_empty() {
            port_list.push(String::new());
        }
        Self {
            worker: None,
            log_rx: None,
            port_list,
            selected_port,
            baud: 115200,
            ch_disp: 1,
            freq_str: "70".into(),
            amp: 0.2,
            soft_mute: false,
            last_amp_send: Instant::now(),
            amp_all: 0.2,
            amp_ic_sel: 0,
            auto_enabled: false,
            auto_period_s: 1.0,
            auto_state: 0,
            auto_last_tick: Instant::now(),
            state: AppState::new(),
            log_lines: Vec::new(),
        }
    }

    fn is_connected(&self) -> bool {
        self.worker.as_ref().map_or(false, |w| w.is_connected())
    }

    fn send(&mut self, line: &str) {
        self.log_append(format!("[PC->ESP32] {}", line));
        if let Some(w) = &self.worker {
            w.send_line(line);
        } else {
            self.log_append("[PC] Not connected".into());
        }
    }

    fn send_all(&mut self, cmds: Vec<String>) {
        for cmd in cmds {
            self.send(&cmd);
        }
    }

    fn log_append(&mut self, s: String) {
        self.log_lines.push(s);
        if self.log_lines.len() > 2000 {
            self.log_lines.drain(0..500);
        }
    }

    fn drain_serial_log(&mut self) {
        if let Some(rx) = &self.log_rx {
            let mut incoming = Vec::new();
            while let Ok(s) = rx.try_recv() {
                incoming.push(s);
            }
            for s in incoming {
                self.log_append(s);
            }
        }
        // Auto-disconnect detection
        if let Some(w) = &self.worker {
            if !w.is_connected() {
                self.log_append("[PC] Port disconnected".into());
                self.worker = None;
                self.log_rx = None;
                if self.auto_enabled {
                    self.auto_enabled = false;
                    self.log_append("[PC] Auto toggle stopped (disconnected)".into());
                }
            }
        }
    }

    fn current_esp_ch(&self) -> usize {
        self.ch_disp.saturating_sub(1)
    }

    fn clamp_ch_disp(&mut self) {
        let ch_n = self.state.ch_n;
        self.ch_disp = self.ch_disp.clamp(1, ch_n);
    }

    fn do_auto_tick(&mut self) {
        let (a, b) = self.state.compute_groups();
        let cmds = if self.auto_state == 0 {
            self.auto_state = 1;
            self.state.activate_group_cmds(&a, &b)
        } else {
            self.auto_state = 0;
            self.state.activate_group_cmds(&b, &a)
        };
        self.send_all(cmds);
    }

    // ── Connection panel ──────────────────────────────────────────────────────

    fn ui_connection(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.label("Port:");
            egui::ComboBox::from_id_salt("port_combo")
                .selected_text(&self.selected_port)
                .show_ui(ui, |ui| {
                    for p in &self.port_list.clone() {
                        ui.selectable_value(&mut self.selected_port, p.clone(), p);
                    }
                });

            if ui.button("Refresh").clicked() {
                self.port_list = list_ports();
                if self.port_list.is_empty() {
                    self.port_list.push(String::new());
                }
                if !self.port_list.contains(&self.selected_port) {
                    self.selected_port = self.port_list[0].clone();
                }
            }

            ui.label("Baud:");
            let mut baud_str = self.baud.to_string();
            let resp = ui.add(egui::TextEdit::singleline(&mut baud_str).desired_width(70.0));
            if resp.changed() {
                if let Ok(v) = baud_str.parse::<u32>() {
                    self.baud = v;
                }
            }

            let btn_label = if self.is_connected() { "Disconnect" } else { "Connect" };
            if ui.button(btn_label).clicked() {
                self.toggle_connect();
            }

            let status = if self.is_connected() {
                format!("Connected: {} @ {}", self.selected_port, self.baud)
            } else {
                "Disconnected".into()
            };
            ui.label(status);
        });
    }

    fn toggle_connect(&mut self) {
        if self.is_connected() {
            if self.auto_enabled {
                self.auto_enabled = false;
                self.log_append("[PC] Auto toggle stopped (force)".into());
            }
            if let Some(mut w) = self.worker.take() {
                w.disconnect();
            }
            self.log_rx = None;
            self.log_append("[PC] Disconnected".into());
        } else {
            if self.selected_port.is_empty() {
                self.log_append("[PC] Error: select a serial port".into());
                return;
            }
            match SerialWorker::connect(&self.selected_port, self.baud) {
                Ok((worker, rx)) => {
                    self.log_append(format!(
                        "[PC] Connected to {} @ {}",
                        self.selected_port, self.baud
                    ));
                    self.worker = Some(worker);
                    self.log_rx = Some(rx);
                    self.send("Q");
                }
                Err(e) => {
                    self.log_append(format!("[PC] Error: {}", e));
                }
            }
        }
    }

    // ── Channel control ───────────────────────────────────────────────────────

    fn ui_channel_control(&mut self, ui: &mut Ui) {
        ui.group(|ui| {
            ui.label("Channel control (1-based UI)");
            ui.separator();

            ui.horizontal(|ui| {
                ui.label("Channel (1..CH_N):");
                if ui
                    .add(
                        egui::DragValue::new(&mut self.ch_disp)
                            .range(1..=self.state.ch_n)
                            .speed(1.0),
                    )
                    .changed()
                {
                    self.clamp_ch_disp();
                    let ch = self.current_esp_ch();
                    self.amp = self.state.ch_amp(ch);
                    self.soft_mute = self.state.ch_soft_mute(ch);
                }
                if ui.button("Q (dump)").clicked() {
                    self.send("Q");
                }
            });

            ui.horizontal(|ui| {
                ui.label("Frequency (Hz):");
                ui.text_edit_singleline(&mut self.freq_str);
                if ui.button("Set F").clicked() {
                    self.set_freq();
                }
            });

            ui.horizontal(|ui| {
                ui.label("Amplitude (0..1):");
                let resp = ui.add(
                    egui::Slider::new(&mut self.amp, 0.0..=1.0)
                        .step_by(0.01)
                        .show_value(true),
                );
                if resp.changed() && self.last_amp_send.elapsed() >= Duration::from_millis(50) {
                    self.last_amp_send = Instant::now();
                    let ch = self.current_esp_ch();
                    let amp = self.amp;
                    let cmds = self.state.set_amp_cmds(ch, amp);
                    self.send_all(cmds);
                }
            });

            let mute_before = self.soft_mute;
            ui.checkbox(&mut self.soft_mute, "Soft mute (M, per-channel)");
            if self.soft_mute != mute_before {
                let ch = self.current_esp_ch();
                let mute = self.soft_mute;
                let cmds = self.state.set_soft_mute_cmds(ch, mute);
                self.send_all(cmds);
            }
        });
    }

    // ── Group control ─────────────────────────────────────────────────────────

    fn ui_group_control(&mut self, ui: &mut Ui) {
        ui.group(|ui| {
            ui.label("Group control  [auto HW mute]  (1 board = 8ch)");
            ui.separator();
            ui.label("Group A = ch 1-4, 9-12 ...  (前半/board)");
            ui.label("Group B = ch 5-8, 13-16 ... (後半/board)");

            ui.horizontal(|ui| {
                if ui.button("Group A ON / B OFF").clicked() {
                    let (a, b) = self.state.compute_groups();
                    let cmds = self.state.activate_group_cmds(&a, &b);
                    self.send_all(cmds);
                }
                if ui.button("Group B ON / A OFF").clicked() {
                    let (a, b) = self.state.compute_groups();
                    let cmds = self.state.activate_group_cmds(&b, &a);
                    self.send_all(cmds);
                }
            });

            ui.horizontal(|ui| {
                if ui.button("Unmute ALL").clicked() {
                    let cmds = self.state.unmute_all_cmds();
                    self.send_all(cmds);
                }
                if ui.button("Mute ALL").clicked() {
                    let cmds = self.state.mute_all_cmds();
                    self.send_all(cmds);
                }
            });

            ui.separator();
            ui.label("Auto toggle:");

            ui.horizontal(|ui| {
                let auto_label = if self.auto_enabled { "Stop" } else { "Start" };
                if ui.button(auto_label).clicked() {
                    self.toggle_auto();
                }
                ui.label("Period (s):");
                ui.add(
                    egui::DragValue::new(&mut self.auto_period_s)
                        .range(0.05..=60.0)
                        .speed(0.1)
                        .fixed_decimals(2),
                );
                let status = if self.auto_enabled { "Running" } else { "Stopped" };
                ui.label(status);
            });
        });
    }

    fn toggle_auto(&mut self) {
        if self.auto_enabled {
            self.auto_enabled = false;
            self.log_append("[PC] Auto toggle stopped".into());
        } else {
            if !self.is_connected() {
                self.log_append("[PC] Error: connect serial first".into());
                return;
            }
            if self.auto_period_s < 0.05 {
                self.log_append("[PC] Error: period too small (>= 0.05s)".into());
                return;
            }
            self.auto_enabled = true;
            self.auto_state = 0;
            self.auto_last_tick = Instant::now();
            self.log_append(format!(
                "[PC] Auto toggle started (period={:.3}s)",
                self.auto_period_s
            ));
        }
    }

    fn tick_auto(&mut self) {
        if !self.auto_enabled {
            return;
        }
        let period = Duration::from_secs_f64(self.auto_period_s);
        if self.auto_last_tick.elapsed() >= period {
            self.auto_last_tick = Instant::now();
            self.do_auto_tick();
        }
    }

    // ── HW mute manual override ───────────────────────────────────────────────

    fn ui_hw_mute(&mut self, ui: &mut Ui) {
        ui.group(|ui| {
            ui.label("Hardware mute  [manual override]");
            ui.separator();

            ui.horizontal(|ui| {
                if ui.button("H all UNMUTE").clicked() {
                    let cmds = self.state.manual_hard_mute_all_cmds(false);
                    self.send_all(cmds);
                }
                if ui.button("H all MUTE").clicked() {
                    let cmds = self.state.manual_hard_mute_all_cmds(true);
                    self.send_all(cmds);
                }
            });

            ui.horizontal(|ui| {
                ui.label("Amp IC:");
                ui.add(
                    egui::DragValue::new(&mut self.amp_ic_sel)
                        .range(0..=self.state.amp_ic_n.saturating_sub(1))
                        .speed(1.0),
                );
                if ui.button("Mute IC").clicked() {
                    let ic = self.amp_ic_sel;
                    let cmds = self.state.manual_hard_mute_ic_cmds(ic, true);
                    self.send_all(cmds);
                }
                if ui.button("Unmute IC").clicked() {
                    let ic = self.amp_ic_sel;
                    let cmds = self.state.manual_hard_mute_ic_cmds(ic, false);
                    self.send_all(cmds);
                }
            });
        });
    }

    // ── Global amplitude ──────────────────────────────────────────────────────

    fn ui_global_amp(&mut self, ui: &mut Ui) {
        ui.group(|ui| {
            ui.label("Global amplitude (A, all channels)");
            ui.separator();

            ui.horizontal(|ui| {
                ui.label("Amplitude ALL (0..1):");
                ui.add(
                    egui::Slider::new(&mut self.amp_all, 0.0..=1.0)
                        .step_by(0.01)
                        .show_value(true),
                );
                if ui.button("Apply ALL").clicked() {
                    let amp = self.amp_all;
                    let cmds = self.state.apply_amp_all_cmds(amp);
                    self.send_all(cmds);
                }
            });
        });
    }

    fn set_freq(&mut self) {
        let esp_ch = self.current_esp_ch();
        match self.freq_str.trim().parse::<f64>() {
            Ok(f) => {
                let f = f.max(0.0);
                self.send(&format!("F {} {:.6}", esp_ch, f));
            }
            Err(_) => {
                self.log_append("[PC] Error: frequency must be a number".into());
            }
        }
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // Drain incoming serial data
        self.drain_serial_log();

        // Auto-toggle timer
        self.tick_auto();
        if self.auto_enabled {
            ctx.request_repaint();
        }

        egui::TopBottomPanel::bottom("status_bar").show(ctx, |ui| {
            ui.label(
                "UI: 1-based channels. ESP32: 0-based. \
                 Amp IC = ch//2. Board = 8ch (IC×4). \
                 HW mute auto-managed by soft mute & amplitude.",
            );
        });

        egui::CentralPanel::default().show(ctx, |ui| {
            // Title + connection row
            ui.heading("ESP32 DAC Controller v3 (Rust / egui)");
            ui.separator();
            self.ui_connection(ui);
            ui.separator();

            // CH_N / AMP_IC_NUM
            ui.horizontal(|ui| {
                ui.label("CH_N:");
                ui.add(
                    egui::DragValue::new(&mut self.state.ch_n)
                        .range(1..=128)
                        .speed(1.0),
                );
                ui.label("AMP_IC_NUM:");
                ui.add(
                    egui::DragValue::new(&mut self.state.amp_ic_n)
                        .range(1..=64)
                        .speed(1.0),
                );
            });
            ui.separator();

            // Left + Right panels
            ui.columns(2, |cols| {
                let left = &mut cols[0];
                left.vertical(|ui| {
                    self.ui_channel_control(ui);
                    ui.add_space(6.0);
                    self.ui_group_control(ui);
                    ui.add_space(6.0);
                    self.ui_hw_mute(ui);
                    ui.add_space(6.0);
                    self.ui_global_amp(ui);
                });

                let right = &mut cols[1];
                right.group(|ui| {
                    ui.label("Log");
                    ui.separator();
                    let text_style = TextStyle::Monospace;
                    let row_height = ui.text_style_height(&text_style);
                    let n = self.log_lines.len();
                    ScrollArea::vertical()
                        .auto_shrink([false, false])
                        .stick_to_bottom(true)
                        .show_rows(ui, row_height, n, |ui, row_range| {
                            for row in row_range {
                                ui.label(
                                    egui::RichText::new(&self.log_lines[row])
                                        .text_style(text_style.clone()),
                                );
                            }
                        });
                });
            });
        });
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        if self.auto_enabled {
            self.auto_enabled = false;
        }
        if let Some(mut w) = self.worker.take() {
            w.disconnect();
        }
    }
}
