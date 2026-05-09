use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::mpsc::UnboundedSender;

pub struct AudioMonitor {
    stream: Option<cpal::Stream>,
    last_sound_time: Arc<Mutex<Instant>>,
    last_beta_time: Arc<Mutex<Option<Instant>>>,
    current_max_amplitude: Arc<Mutex<f32>>,
    alpha: f32,
    beta: f32,
}

impl AudioMonitor {
    pub fn new(alpha: f32, beta: f32) -> Self {
        Self {
            stream: None,
            last_sound_time: Arc::new(Mutex::new(Instant::now())),
            last_beta_time: Arc::new(Mutex::new(None)),
            current_max_amplitude: Arc::new(Mutex::new(0.0)),
            alpha,
            beta,
        }
    }

    pub fn get_amplitude(&self) -> f32 {
        *self.current_max_amplitude.lock().unwrap()
    }

    /// 発話開始済みかつ alpha を最後に超えた時刻から silence_time 秒経過したか
    pub fn is_speech_ended(&self, silence_time: f32) -> bool {
        if !self.has_spoken() {
            return false;
        }
        self.last_sound_time.lock().unwrap().elapsed()
            >= Duration::from_secs_f32(silence_time)
    }

    /// beta を超えた時刻が存在する（発話開始済み）
    pub fn has_spoken(&self) -> bool {
        self.last_beta_time.lock().unwrap().is_some()
    }

    pub fn reset_spoken(&self) {
        *self.last_beta_time.lock().unwrap() = None;
    }

    #[allow(dead_code)]
    pub fn silence_elapsed(&self) -> f32 {
        let t = self.last_sound_time.lock().unwrap();
        t.elapsed().as_secs_f32()
    }

    pub fn start(
        &mut self,
        device_name: Option<&str>,
        chunk_sender: UnboundedSender<Vec<f32>>,
    ) -> Result<(), String> {
        let host = cpal::default_host();

        let device = if let Some(name) = device_name {
            host.input_devices()
                .map_err(|e| format!("Failed to get input devices: {}", e))?
                .find(|d| d.name().map(|n| n == name).unwrap_or(false))
                .ok_or(format!("Input device '{}' not found", name))?
        } else {
            host.default_input_device()
                .ok_or("No input device available")?
        };

        let device_name_str = device.name().unwrap_or_else(|_| "unknown".to_string());
        println!("[Audio] Using device: {}", device_name_str);

        let default_config = device
            .default_input_config()
            .map_err(|e| format!("Failed to get default input config: {}", e))?;

        println!(
            "[Audio] Default config: {:?}, rate={}Hz, channels={}",
            default_config.sample_format(),
            default_config.sample_rate().0,
            default_config.channels()
        );
        println!("[Audio] alpha={:.4}, beta={:.4}", self.alpha, self.beta);

        let mono_config = cpal::StreamConfig {
            channels: 1,
            sample_rate: cpal::SampleRate(24000),
            buffer_size: cpal::BufferSize::Default,
        };
        println!("[Audio] Trying 24kHz mono config...");

        let last_sound = Arc::clone(&self.last_sound_time);
        let last_beta = Arc::clone(&self.last_beta_time);
        let max_amp = Arc::clone(&self.current_max_amplitude);
        let alpha = self.alpha;
        let beta = self.beta;
        let chunk_size = (24000_f32 * 0.1) as usize; // 100ms @ 24kHz

        let stream_result = match default_config.sample_format() {
            cpal::SampleFormat::F32 => build_stream::<f32>(
                &device,
                &mono_config,
                last_sound.clone(),
                last_beta.clone(),
                max_amp.clone(),
                alpha,
                beta,
                chunk_sender.clone(),
                chunk_size,
            ),
            cpal::SampleFormat::I16 => build_stream::<i16>(
                &device,
                &mono_config,
                last_sound.clone(),
                last_beta.clone(),
                max_amp.clone(),
                alpha,
                beta,
                chunk_sender.clone(),
                chunk_size,
            ),
            cpal::SampleFormat::U16 => build_stream::<u16>(
                &device,
                &mono_config,
                last_sound.clone(),
                last_beta.clone(),
                max_amp.clone(),
                alpha,
                beta,
                chunk_sender.clone(),
                chunk_size,
            ),
            _ => Err("Unsupported sample format".to_string()),
        };

        // 24kHz モノが失敗したらデフォルト設定にフォールバック
        let stream = match stream_result {
            Ok(s) => {
                println!("[Audio] Stream opened at 24kHz mono");
                s
            }
            Err(e) => {
                println!("[Audio] 24kHz mono failed ({}), falling back to default config", e);
                let default_stream_config = default_config.config();
                let channels = default_stream_config.channels;
                let rate = default_stream_config.sample_rate.0;
                println!("[Audio] Fallback: rate={}Hz, channels={}", rate, channels);
                let fallback_chunk_size = (rate as f32 * 0.1) as usize;

                match default_config.sample_format() {
                    cpal::SampleFormat::F32 => build_stream_with_channels::<f32>(
                        &device,
                        &default_stream_config,
                        last_sound,
                        last_beta,
                        max_amp,
                        alpha,
                        beta,
                        channels,
                        chunk_sender,
                        fallback_chunk_size,
                    ),
                    cpal::SampleFormat::I16 => build_stream_with_channels::<i16>(
                        &device,
                        &default_stream_config,
                        last_sound,
                        last_beta,
                        max_amp,
                        alpha,
                        beta,
                        channels,
                        chunk_sender,
                        fallback_chunk_size,
                    ),
                    cpal::SampleFormat::U16 => build_stream_with_channels::<u16>(
                        &device,
                        &default_stream_config,
                        last_sound,
                        last_beta,
                        max_amp,
                        alpha,
                        beta,
                        channels,
                        chunk_sender,
                        fallback_chunk_size,
                    ),
                    _ => Err("Unsupported sample format".to_string()),
                }?
            }
        };

        stream
            .play()
            .map_err(|e| format!("Failed to play stream: {}", e))?;
        println!("[Audio] Stream started");
        self.stream = Some(stream);
        Ok(())
    }

    pub fn stop(&mut self) {
        println!("[Audio] Stream stopped");
        self.stream = None;
    }
}

#[allow(clippy::too_many_arguments)]
fn build_stream<T>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    last_sound_time: Arc<Mutex<Instant>>,
    last_beta_time: Arc<Mutex<Option<Instant>>>,
    current_max_amplitude: Arc<Mutex<f32>>,
    alpha: f32,
    beta: f32,
    chunk_sender: UnboundedSender<Vec<f32>>,
    chunk_size: usize,
) -> Result<cpal::Stream, String>
where
    T: cpal::Sample + cpal::SizedSample,
    f32: cpal::FromSample<T>,
{
    let err_fn = |err| eprintln!("Audio stream error: {}", err);
    let mut local_chunk: Vec<f32> = Vec::with_capacity(chunk_size);

    device
        .build_input_stream(
            config,
            move |data: &[T], _: &cpal::InputCallbackInfo| {
                let mut has_alpha_sound = false;
                let mut has_beta_sound = false;
                let mut max_amplitude = 0.0f32;

                for &sample in data.iter() {
                    let s: f32 = cpal::Sample::from_sample(sample);
                    let abs = s.abs();
                    max_amplitude = max_amplitude.max(abs);
                    if abs > alpha {
                        has_alpha_sound = true;
                    }
                    if abs > beta {
                        has_beta_sound = true;
                    }
                    local_chunk.push(s);
                    if local_chunk.len() >= chunk_size {
                        let _ = chunk_sender.send(local_chunk.drain(..).collect());
                    }
                }

                {
                    let mut m = current_max_amplitude.lock().unwrap();
                    *m = m.max(max_amplitude) * 0.95;
                }
                if has_alpha_sound {
                    *last_sound_time.lock().unwrap() = Instant::now();
                }
                if has_beta_sound {
                    *last_beta_time.lock().unwrap() = Some(Instant::now());
                }
            },
            err_fn,
            None,
        )
        .map_err(|e| format!("Failed to build input stream: {}", e))
}

#[allow(clippy::too_many_arguments)]
fn build_stream_with_channels<T>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    last_sound_time: Arc<Mutex<Instant>>,
    last_beta_time: Arc<Mutex<Option<Instant>>>,
    current_max_amplitude: Arc<Mutex<f32>>,
    alpha: f32,
    beta: f32,
    channels: u16,
    chunk_sender: UnboundedSender<Vec<f32>>,
    chunk_size: usize,
) -> Result<cpal::Stream, String>
where
    T: cpal::Sample + cpal::SizedSample,
    f32: cpal::FromSample<T>,
{
    let err_fn = |err| eprintln!("Audio stream error: {}", err);
    let mut local_chunk: Vec<f32> = Vec::with_capacity(chunk_size);

    device
        .build_input_stream(
            config,
            move |data: &[T], _: &cpal::InputCallbackInfo| {
                let mut has_alpha_sound = false;
                let mut has_beta_sound = false;
                let mut max_amplitude = 0.0f32;

                let mono: Vec<f32> = if channels == 1 {
                    data.iter()
                        .map(|&s| <f32 as cpal::Sample>::from_sample(s))
                        .collect()
                } else {
                    data.chunks_exact(channels as usize)
                        .map(|chunk| {
                            let sum: f32 = chunk
                                .iter()
                                .map(|&s| <f32 as cpal::Sample>::from_sample(s))
                                .sum();
                            sum / channels as f32
                        })
                        .collect()
                };

                for s in mono {
                    let abs = s.abs();
                    max_amplitude = max_amplitude.max(abs);
                    if abs > alpha {
                        has_alpha_sound = true;
                    }
                    if abs > beta {
                        has_beta_sound = true;
                    }
                    local_chunk.push(s);
                    if local_chunk.len() >= chunk_size {
                        let _ = chunk_sender.send(local_chunk.drain(..).collect());
                    }
                }

                {
                    let mut m = current_max_amplitude.lock().unwrap();
                    *m = m.max(max_amplitude) * 0.95;
                }
                if has_alpha_sound {
                    *last_sound_time.lock().unwrap() = Instant::now();
                }
                if has_beta_sound {
                    *last_beta_time.lock().unwrap() = Some(Instant::now());
                }
            },
            err_fn,
            None,
        )
        .map_err(|e| format!("Failed to build input stream: {}", e))
}

pub fn get_input_devices() -> Result<Vec<String>, String> {
    let host = cpal::default_host();
    let devices = host
        .input_devices()
        .map_err(|e| format!("Failed to get input devices: {}", e))?;
    Ok(devices
        .filter_map(|d| d.name().ok())
        .collect())
}
