mod audio;
mod config;
mod osc;
mod translate;

use audio::{get_input_devices, AudioMonitor};
use config::Config;
use eframe::egui;
use osc::OscClient;
use std::sync::{Arc, Mutex};
use std::time::Instant;
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use translate::{AudioChunk, TranslateEvent};

/// 1発話の区切りと判定する alpha 無音継続時間（秒）。
/// `config.silence_time` は WS を完全切断するまでの idle 時間（デフォルト 30 分）。
const UTTERANCE_COMMIT_SILENCE_SECS: f32 = 1.5;

const LANG_PRESETS: &[(&str, &str)] = &[
    ("JA", "ja"),
    ("EN", "en"),
    ("ZH", "zh"),
    ("KO", "ko"),
    ("FR", "fr"),
    ("DE", "de"),
    ("ES", "es"),
    ("PT", "pt"),
];

fn main() -> eframe::Result<()> {
    let config = Config::load();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([400.0, 560.0])
            .with_resizable(false),
        ..Default::default()
    };
    eframe::run_native(
        "VRC GPT Realtime Translate",
        options,
        Box::new(move |cc| {
            let mut fonts = egui::FontDefinitions::default();
            fonts.font_data.insert(
                "noto_jp".to_owned(),
                egui::FontData::from_static(include_bytes!("../fonts/NotoSansJP-Regular.ttf")),
            );
            fonts.font_data.insert(
                "noto_sc".to_owned(),
                egui::FontData::from_static(include_bytes!("../fonts/NotoSansSC-Regular.ttf")),
            );
            fonts
                .families
                .entry(egui::FontFamily::Proportional)
                .or_default()
                .insert(0, "noto_jp".to_owned());
            fonts
                .families
                .entry(egui::FontFamily::Proportional)
                .or_default()
                .push("noto_sc".to_owned());
            fonts
                .families
                .entry(egui::FontFamily::Monospace)
                .or_default()
                .insert(0, "noto_jp".to_owned());
            fonts
                .families
                .entry(egui::FontFamily::Monospace)
                .or_default()
                .push("noto_sc".to_owned());
            cc.egui_ctx.set_fonts(fonts);
            Ok(Box::new(App::new(config)))
        }),
    )
}

#[derive(PartialEq)]
enum State {
    Idle,
    Listening,
    Speaking,
}

#[derive(PartialEq)]
enum CalibPhase {
    Speech,
    Quiet,
}

struct App {
    config: Config,
    state: State,

    monitor: Option<AudioMonitor>,
    // bridge タスクが参照する送信先（None のとき = 非発話中、チャンクを捨てる）
    audio_router: Option<Arc<Mutex<Option<UnboundedSender<AudioChunk>>>>>,
    // 長寿命 WS セッションへの送信口。None なら WS は閉じている
    session_tx: Option<UnboundedSender<AudioChunk>>,
    event_rx: Option<UnboundedReceiver<TranslateEvent>>,
    tokio_rt: Option<tokio::runtime::Runtime>,
    osc_client: Option<OscClient>,

    translated_text: String,
    status: String,

    available_devices: Vec<String>,
    selected_device_idx: usize,

    show_settings: bool,
    s_api_key: String,
    s_alpha: f32,
    s_silence_time: f32,
    s_beta: f32,
    s_osc_port: u16,
    s_target_lang: String,

    // キャリブレーション
    calib_phase: Option<CalibPhase>,
    calib_start: Option<Instant>,
    calib_samples: Vec<f32>,
    calib_monitor_started: bool,
    calib_status: String,
}

impl App {
    fn new(config: Config) -> Self {
        let mut available_devices = get_input_devices().unwrap_or_default();
        available_devices.insert(0, "既定のデバイス".to_string());
        let selected_device_idx = if let Some(ref name) = config.device {
            available_devices.iter().position(|d| d == name).unwrap_or(0)
        } else {
            0
        };
        let s_api_key = config.api_key.clone();
        let s_alpha = config.alpha;
        let s_silence_time = config.silence_time;
        let s_beta = config.beta;
        let s_osc_port = config.osc_port;
        let s_target_lang = config.target_lang.clone();
        Self {
            config,
            state: State::Idle,
            monitor: None,
            audio_router: None,
            session_tx: None,
            event_rx: None,
            tokio_rt: None,
            osc_client: None,
            translated_text: String::new(),
            status: String::new(),
            available_devices,
            selected_device_idx,
            show_settings: false,
            s_api_key,
            s_alpha,
            s_silence_time,
            s_beta,
            s_osc_port,
            s_target_lang,
            calib_phase: None,
            calib_start: None,
            calib_samples: Vec::new(),
            calib_monitor_started: false,
            calib_status: String::new(),
        }
    }

    /// マイク監視を開始する。bridge タスクは audio_router を経由して per-utterance チャンネルへ転送。
    fn start_listening(&mut self) {
        // OSC クライアント（使い回し）を作成
        match OscClient::new(self.config.osc_port) {
            Ok(c) => self.osc_client = Some(c),
            Err(e) => {
                self.status = format!("OSC 初期化失敗: {}", e);
                return;
            }
        }

        let (raw_tx, mut raw_rx) = unbounded_channel::<Vec<f32>>();

        let alpha = self.config.alpha_amplitude();
        let beta = self.config.beta_amplitude();
        let mut monitor = AudioMonitor::new(alpha, beta);
        let device = if self.selected_device_idx == 0 {
            None
        } else {
            self.available_devices
                .get(self.selected_device_idx)
                .map(|s| s.as_str())
        };
        if let Err(e) = monitor.start(device, raw_tx) {
            self.status = format!("マイク起動失敗: {}", e);
            return;
        }

        let audio_router: Arc<Mutex<Option<UnboundedSender<AudioChunk>>>> =
            Arc::new(Mutex::new(None));
        let router_clone = audio_router.clone();

        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.spawn(async move {
            while let Some(chunk) = raw_rx.recv().await {
                let guard = router_clone.lock().unwrap();
                if let Some(ref tx) = *guard {
                    let _ = tx.send(AudioChunk::Data(chunk));
                }
            }
        });

        println!("[App] State: Idle -> Listening");
        self.monitor = Some(monitor);
        self.audio_router = Some(audio_router);
        self.tokio_rt = Some(rt);
        self.state = State::Listening;
        self.translated_text.clear();
        self.status = "監視中 (発話を待っています)".to_string();
    }

    /// 長寿命 WS セッションを開く（まだ無ければ）。
    fn open_session_if_needed(&mut self) {
        if self.session_tx.is_some() {
            return;
        }
        let (audio_chunk_tx, audio_chunk_rx) = unbounded_channel::<AudioChunk>();
        let (event_tx, event_rx) = unbounded_channel::<TranslateEvent>();

        let api_key = self.config.api_key.clone();
        let target_lang = self.config.target_lang.clone();
        if let Some(ref rt) = self.tokio_rt {
            rt.spawn(async move {
                translate::run_translation_session(api_key, target_lang, audio_chunk_rx, event_tx)
                    .await;
            });
        }
        println!("[App] WS session opened");
        self.session_tx = Some(audio_chunk_tx);
        self.event_rx = Some(event_rx);
    }

    /// 発話開始: WS 未接続なら開き、bridge にチャンク転送を許可する。
    fn begin_utterance(&mut self) {
        self.open_session_if_needed();
        if let (Some(router), Some(tx)) = (&self.audio_router, &self.session_tx) {
            *router.lock().unwrap() = Some(tx.clone());
        }
        self.translated_text.clear();
        self.state = State::Speaking;
        self.status = "翻訳中...".to_string();
        println!("[App] State: Listening -> Speaking");
    }

    /// 1発話終了: bridge の転送を止め、サーバーに commit 指示（WS は維持）。
    fn commit_current_utterance(&mut self) {
        println!(
            "[App] Utterance silence (>{:.1}s) -> commit (WS stays alive)",
            UTTERANCE_COMMIT_SILENCE_SECS
        );
        println!("[App] Final translation: {:?}", self.translated_text);
        if let Some(ref router) = self.audio_router {
            *router.lock().unwrap() = None;
        }
        if let Some(ref tx) = self.session_tx {
            let _ = tx.send(AudioChunk::CommitUtterance);
        }
        if let Some(ref m) = self.monitor {
            m.reset_spoken();
        }
        self.state = State::Listening;
        self.status = "監視中 (発話を待っています)".to_string();
    }

    /// 長時間無音で WS を完全に閉じる。
    fn close_idle_session(&mut self) {
        println!(
            "[App] Idle silence (>{:.1}s) -> closing WS",
            self.config.silence_time
        );
        if let Some(ref router) = self.audio_router {
            *router.lock().unwrap() = None;
        }
        if let Some(tx) = self.session_tx.take() {
            let _ = tx.send(AudioChunk::End);
        }
        self.event_rx = None;
        self.status = "監視中 (WS 切断済み / 次の発話で再接続)".to_string();
    }

    fn stop(&mut self) {
        println!("[App] State: -> Idle (stopped by user)");
        if let Some(ref router) = self.audio_router {
            *router.lock().unwrap() = None;
        }
        if let Some(tx) = self.session_tx.take() {
            let _ = tx.send(AudioChunk::End);
        }
        self.audio_router = None;
        if let Some(mut m) = self.monitor.take() {
            m.stop();
        }
        self.event_rx = None;
        if let Some(rt) = self.tokio_rt.take() {
            rt.shutdown_background();
        }
        self.osc_client = None;
        self.state = State::Idle;
        self.status = String::new();
    }

    fn start_calib_monitor(&mut self) {
        if self.monitor.is_some() {
            return;
        }
        let (raw_tx, _raw_rx) = unbounded_channel::<Vec<f32>>();
        let mut monitor = AudioMonitor::new(0.0, 0.0);
        let device = if self.selected_device_idx == 0 {
            None
        } else {
            self.available_devices
                .get(self.selected_device_idx)
                .map(|s| s.as_str())
        };
        if monitor.start(device, raw_tx).is_ok() {
            self.monitor = Some(monitor);
            self.calib_monitor_started = true;
        }
    }

    fn stop_calib_monitor_if_needed(&mut self) {
        if self.calib_monitor_started {
            if let Some(mut m) = self.monitor.take() {
                m.stop();
            }
            self.calib_monitor_started = false;
        }
    }

    fn amplitude_to_dbfs(amp: f32) -> f32 {
        if amp <= 0.0 {
            -96.0
        } else {
            20.0 * amp.log10()
        }
    }

    fn percentile(mut samples: Vec<f32>, p: f32) -> f32 {
        if samples.is_empty() {
            return 0.0;
        }
        samples.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let idx = ((samples.len() as f32 * p) as usize).min(samples.len() - 1);
        samples[idx]
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // --- 翻訳イベント処理 ---
        if let Some(rx) = &mut self.event_rx {
            while let Ok(event) = rx.try_recv() {
                match event {
                    TranslateEvent::Connected => {
                        println!("[App] WebSocket connected");
                    }
                    TranslateEvent::TextDelta(delta) => {
                        self.translated_text.push_str(&delta);
                        if let Some(ref client) = self.osc_client {
                            if let Err(e) = client.send_chatbox(&self.translated_text) {
                                eprintln!("[App] OSC send error: {}", e);
                            }
                        }
                    }
                    TranslateEvent::Disconnected => {
                        println!("[App] WebSocket disconnected");
                    }
                    TranslateEvent::Error(e) => {
                        eprintln!("[App] Translate error: {}", e);
                        self.status = format!("エラー: {}", e);
                    }
                }
            }
        }

        // --- 発話検出 (Listening → Speaking) ---
        if self.state == State::Listening {
            if let Some(ref m) = self.monitor {
                if m.has_spoken() {
                    println!("[App] Speech detected -> begin utterance");
                    self.begin_utterance();
                }
            }
        }

        // --- 無音検出 (Speaking → Listening): 1.5s alpha 無音で utterance commit ---
        if self.state == State::Speaking {
            if let Some(ref m) = self.monitor {
                if m.has_spoken() && m.is_speech_ended(UTTERANCE_COMMIT_SILENCE_SECS) {
                    self.commit_current_utterance();
                }
            }
        }

        // --- WS idle 切断: Listening 中に silence_time 秒 alpha 無音が続いたら閉じる ---
        if self.state == State::Listening && self.session_tx.is_some() {
            let silence_elapsed = self
                .monitor
                .as_ref()
                .map(|m| m.silence_elapsed())
                .unwrap_or(0.0);
            if silence_elapsed >= self.config.silence_time {
                self.close_idle_session();
            }
        }

        // --- キャリブレーション処理 ---
        if let Some(ref phase) = self.calib_phase {
            let amp = self.monitor.as_ref().map(|m| m.get_amplitude()).unwrap_or(0.0);
            self.calib_samples.push(amp);

            let elapsed = self
                .calib_start
                .map(|t| t.elapsed().as_secs_f32())
                .unwrap_or(0.0);
            let remaining = (3.0 - elapsed).max(0.0);

            match phase {
                CalibPhase::Speech => {
                    self.calib_status = format!("発話中... {:.1}秒", remaining);
                    if elapsed >= 3.0 {
                        let p75 = Self::percentile(self.calib_samples.clone(), 0.75);
                        // 発話の P75 振幅 → dBFS → beta（-70 ~ -5 の範囲にクランプ）
                        self.s_beta = Self::amplitude_to_dbfs(p75).max(-70.0).min(-5.0);
                        println!("[Calib] Speech P75 amp={:.4}, beta={:.1}dB", p75, self.s_beta);
                        self.calib_samples.clear();
                        self.calib_phase = Some(CalibPhase::Quiet);
                        self.calib_start = Some(Instant::now());
                        self.calib_status = "次: 3秒間黙ってください".to_string();
                    }
                }
                CalibPhase::Quiet => {
                    self.calib_status = format!("無音中... {:.1}秒", remaining);
                    if elapsed >= 3.0 {
                        let avg = self.calib_samples.iter().copied().sum::<f32>()
                            / self.calib_samples.len().max(1) as f32;
                        // 無音の平均振幅 → dBFS → alpha（-80 ~ -10 の範囲にクランプ）
                        self.s_alpha = Self::amplitude_to_dbfs(avg).max(-80.0).min(-10.0);
                        println!("[Calib] Quiet avg amp={:.4}, alpha={:.1}dB", avg, self.s_alpha);
                        if self.s_alpha >= self.s_beta {
                            self.s_alpha = self.s_beta - 5.0;
                        }
                        self.calib_samples.clear();
                        self.calib_phase = None;
                        self.calib_start = None;
                        self.stop_calib_monitor_if_needed();
                        self.calib_status =
                            format!("完了: α={:.1}dB, β={:.1}dB", self.s_alpha, self.s_beta);
                    }
                }
            }
        }

        let amplitude = self
            .monitor
            .as_ref()
            .map(|m| m.get_amplitude())
            .unwrap_or(0.0);
        let amplitude_db = Self::amplitude_to_dbfs(amplitude);

        // --- メインパネル ---
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.heading("VRC GPT Realtime Translate");
            ui.add_space(6.0);

            // ボタン行
            ui.horizontal(|ui| {
                match self.state {
                    State::Idle => {
                        if ui.button("▶ Start Listening").clicked() {
                            if self.config.api_key.is_empty() {
                                self.status = "API Key が設定されていません".to_string();
                            } else {
                                self.start_listening();
                            }
                        }
                    }
                    _ => {
                        if ui.button("■ Stop").clicked() {
                            self.stop();
                        }
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("⚙").clicked() {
                        self.show_settings = true;
                    }
                });
            });
            ui.add_space(4.0);

            // ボリュームメーター（-80dB ~ 0dB の対数スケール）
            let bar_width = ui.available_width();
            let (rect, _) = ui.allocate_exact_size(egui::vec2(bar_width, 10.0), egui::Sense::hover());
            let db_min = -80.0_f32;
            let db_max = 0.0_f32;
            let amp_ratio = ((amplitude_db - db_min) / (db_max - db_min)).clamp(0.0, 1.0);
            let alpha_ratio = ((self.config.alpha - db_min) / (db_max - db_min)).clamp(0.0, 1.0);
            let beta_ratio = ((self.config.beta - db_min) / (db_max - db_min)).clamp(0.0, 1.0);
            let painter = ui.painter();
            painter.rect_filled(rect, 2.0, egui::Color32::from_gray(50));
            let filled = egui::Rect::from_min_size(
                rect.min,
                egui::vec2(rect.width() * amp_ratio, 10.0),
            );
            let bar_color = if amplitude_db > self.config.beta {
                egui::Color32::from_rgb(80, 200, 80)
            } else if amplitude_db > self.config.alpha {
                egui::Color32::from_rgb(180, 180, 80)
            } else {
                egui::Color32::from_gray(120)
            };
            painter.rect_filled(filled, 2.0, bar_color);
            painter.vline(
                rect.min.x + rect.width() * alpha_ratio,
                rect.y_range(),
                egui::Stroke::new(1.0, egui::Color32::from_rgb(100, 100, 255)),
            );
            painter.vline(
                rect.min.x + rect.width() * beta_ratio,
                rect.y_range(),
                egui::Stroke::new(1.0, egui::Color32::from_rgb(255, 100, 100)),
            );
            // 現在の音量を dBFS で右端に小さく表示
            ui.horizontal(|ui| {
                ui.add_space(4.0);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.small(format!("{:.1} dBFS", amplitude_db));
                });
            });
            ui.add_space(2.0);

            ui.label(&self.status);
            ui.add_space(4.0);

            // 翻訳テキスト
            ui.label("翻訳テキスト:");
            egui::ScrollArea::vertical()
                .max_height(100.0)
                .show(ui, |ui| {
                    let mut text = self.translated_text.clone();
                    ui.add_sized(
                        egui::vec2(ui.available_width(), 80.0),
                        egui::TextEdit::multiline(&mut text).interactive(false),
                    );
                });

            ui.add_space(8.0);
            ui.separator();
            ui.add_space(4.0);

            // --- 翻訳先言語クイック選択 (即座に反映) ---
            ui.horizontal(|ui| {
                ui.label("翻訳先:");
                for &(label, code) in LANG_PRESETS {
                    let selected = self.config.target_lang == code;
                    let btn = egui::Button::new(label).selected(selected);
                    if ui.add(btn).clicked() {
                        println!("[App] target_lang changed to {}", code);
                        self.config.target_lang = code.to_string();
                        self.s_target_lang = code.to_string();
                        let _ = self.config.save();
                    }
                }
            });
        });

        // --- 設定モーダル ---
        if self.show_settings {
            egui::Window::new("Settings")
                .collapsible(false)
                .resizable(false)
                .show(ctx, |ui| {
                    egui::ScrollArea::vertical()
                        .max_height(420.0)
                        .show(ui, |ui| {
                            // API Key
                            ui.label("OpenAI API Key:");
                            ui.add(
                                egui::TextEdit::singleline(&mut self.s_api_key)
                                    .password(true)
                                    .desired_width(f32::INFINITY),
                            );
                            ui.add_space(8.0);

                            // Input device
                            ui.label("Input Device:");
                            egui::ComboBox::from_id_salt("device_combo")
                                .selected_text(
                                    self.available_devices
                                        .get(self.selected_device_idx)
                                        .unwrap_or(&"既定".to_string()),
                                )
                                .show_ui(ui, |ui| {
                                    for (i, name) in self.available_devices.iter().enumerate() {
                                        ui.selectable_value(
                                            &mut self.selected_device_idx,
                                            i,
                                            name,
                                        );
                                    }
                                });
                            ui.add_space(8.0);

                            // 閾値スライダー（-80 ~ 0 dBFS）
                            ui.label(format!("無音閾値 α (dBFS): {:.1}", self.s_alpha));
                            ui.add(egui::Slider::new(&mut self.s_alpha, -80.0..=0.0));
                            ui.add_space(4.0);

                            ui.label(format!(
                                "WS 自動切断までの無音時間 (秒): {:.0}",
                                self.s_silence_time
                            ));
                            ui.add(
                                egui::Slider::new(&mut self.s_silence_time, 60.0..=3600.0)
                                    .logarithmic(true),
                            );
                            ui.add_space(4.0);

                            ui.label(format!("発話閾値 β (dBFS): {:.1}", self.s_beta));
                            ui.add(egui::Slider::new(&mut self.s_beta, -80.0..=0.0));
                            if self.s_alpha >= self.s_beta {
                                ui.colored_label(egui::Color32::RED, "⚠ α < β が必要");
                            }
                            ui.add_space(8.0);

                            // --- キャリブレーション ---
                            ui.separator();
                            ui.label("キャリブレーション:");
                            if !self.calib_status.is_empty() {
                                ui.label(&self.calib_status.clone());
                            }
                            if self.calib_phase.is_none() {
                                if ui.button("▶ 自動キャリブレーション開始").clicked() {
                                    self.start_calib_monitor();
                                    self.calib_phase = Some(CalibPhase::Speech);
                                    self.calib_start = Some(Instant::now());
                                    self.calib_samples.clear();
                                    self.calib_status = "3秒間話してください...".to_string();
                                }
                            } else if ui.button("✕ キャンセル").clicked() {
                                self.calib_phase = None;
                                self.calib_start = None;
                                self.calib_samples.clear();
                                self.stop_calib_monitor_if_needed();
                                self.calib_status = String::new();
                            }
                            ui.add_space(8.0);

                            // VRChat OSC Port
                            ui.label("VRChat OSC Port:");
                            let mut port_str = self.s_osc_port.to_string();
                            ui.text_edit_singleline(&mut port_str);
                            if let Ok(v) = port_str.parse::<u16>() {
                                if v > 0 {
                                    self.s_osc_port = v;
                                }
                            }
                            ui.add_space(8.0);

                            // 翻訳言語
                            ui.separator();
                            ui.label("翻訳先言語:");
                            ui.horizontal_wrapped(|ui| {
                                for &(label, code) in LANG_PRESETS {
                                    let selected = self.s_target_lang == code;
                                    if ui
                                        .add(egui::Button::new(label).selected(selected))
                                        .clicked()
                                    {
                                        self.s_target_lang = code.to_string();
                                    }
                                }
                            });
                            ui.text_edit_singleline(&mut self.s_target_lang);
                        });

                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        let can_save = self.s_alpha < self.s_beta && self.calib_phase.is_none();
                        ui.add_enabled_ui(can_save, |ui| {
                            if ui.button("Save").clicked() {
                                self.config.api_key = self.s_api_key.trim().to_string();
                                self.config.device = if self.selected_device_idx == 0 {
                                    None
                                } else {
                                    self.available_devices
                                        .get(self.selected_device_idx)
                                        .cloned()
                                };
                                self.config.alpha = self.s_alpha;
                                self.config.silence_time = self.s_silence_time;
                                self.config.beta = self.s_beta;
                                let osc_port_changed = self.config.osc_port != self.s_osc_port;
                                self.config.osc_port = self.s_osc_port;
                                self.config.target_lang = self.s_target_lang.trim().to_string();
                                if let Err(e) = self.config.save() {
                                    eprintln!("Config save failed: {}", e);
                                }
                                // Listening 中に OSC port が変わったら再生成
                                if osc_port_changed && self.osc_client.is_some() {
                                    match OscClient::new(self.config.osc_port) {
                                        Ok(c) => self.osc_client = Some(c),
                                        Err(e) => eprintln!("[App] OSC rebuild failed: {}", e),
                                    }
                                }
                                self.show_settings = false;
                            }
                        });
                        if ui.button("Cancel").clicked() {
                            self.s_api_key = self.config.api_key.clone();
                            self.s_alpha = self.config.alpha;
                            self.s_silence_time = self.config.silence_time;
                            self.s_beta = self.config.beta;
                            self.s_osc_port = self.config.osc_port;
                            self.s_target_lang = self.config.target_lang.clone();
                            if self.calib_phase.is_some() {
                                self.calib_phase = None;
                                self.calib_start = None;
                                self.calib_samples.clear();
                                self.stop_calib_monitor_if_needed();
                                self.calib_status = String::new();
                            }
                            self.show_settings = false;
                        }
                    });
                });
        }

        if self.state != State::Idle || self.calib_phase.is_some() {
            ctx.request_repaint();
        } else {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
    }
}
