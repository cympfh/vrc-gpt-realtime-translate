use base64::{engine::general_purpose::STANDARD, Engine};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};
use tokio_tungstenite::{connect_async, tungstenite::Message};


#[derive(Debug)]
pub enum AudioChunk {
    Data(Vec<f32>),
    /// 発話区切り: input_audio_buffer.commit を送るが WS は維持
    CommitUtterance,
    /// セッション終了: WS を閉じる
    End,
}

#[derive(Debug)]
pub enum TranslateEvent {
    Connected,
    TextDelta(String),
    Disconnected,
    Error(String),
}

pub async fn run_translation_session(
    api_key: String,
    target_lang: String,
    mut audio_rx: UnboundedReceiver<AudioChunk>,
    event_tx: UnboundedSender<TranslateEvent>,
) {
    let url = "wss://api.openai.com/v1/realtime/translations?model=gpt-realtime-translate";
    println!("[Translate] Connecting to {}", url);
    println!("[Translate] target_lang={}", target_lang);

    let request = {
        use tokio_tungstenite::tungstenite::client::IntoClientRequest;
        let mut req = url.into_client_request().unwrap();
        req.headers_mut().insert(
            "Authorization",
            format!("Bearer {}", api_key).parse().unwrap(),
        );
        req
    };

    let (ws_stream, response) = match connect_async(request).await {
        Ok(r) => r,
        Err(e) => {
            eprintln!("[Translate] WebSocket connect failed: {}", e);
            let _ = event_tx.send(TranslateEvent::Error(format!("WebSocket connect failed: {}", e)));
            return;
        }
    };
    println!("[Translate] Connected (HTTP {})", response.status());

    let _ = event_tx.send(TranslateEvent::Connected);

    let (mut write, mut read) = ws_stream.split();

    // session.update: 翻訳先言語を設定
    let session_update = json!({
        "type": "session.update",
        "session": {
            "audio": {
                "output": {
                    "language": target_lang
                }
            }
        }
    });
    println!("[Translate] Sending session.update: {}", session_update);
    if let Err(e) = write
        .send(Message::Text(session_update.to_string().into()))
        .await
    {
        eprintln!("[Translate] session.update failed: {}", e);
        let _ = event_tx.send(TranslateEvent::Error(format!("session.update failed: {}", e)));
        return;
    }

    // 送信タスク: audio_rx から受け取って WebSocket に送信
    let event_tx_clone = event_tx.clone();
    let send_task = tokio::spawn(async move {
        let mut chunk_count = 0usize;
        loop {
            match audio_rx.recv().await {
                Some(AudioChunk::Data(samples)) => {
                    let pcm16 = f32_to_pcm16(&samples);
                    let b64 = STANDARD.encode(&pcm16);
                    chunk_count += 1;
                    println!(
                        "[Translate] Sending audio chunk #{} ({} samples, {} bytes pcm16)",
                        chunk_count,
                        samples.len(),
                        pcm16.len()
                    );
                    let msg = json!({
                        "type": "session.input_audio_buffer.append",
                        "audio": b64
                    });
                    if let Err(e) = write.send(Message::Text(msg.to_string().into())).await {
                        eprintln!("[Translate] Audio send failed: {}", e);
                        let _ = event_tx_clone
                            .send(TranslateEvent::Error(format!("Audio send failed: {}", e)));
                        break;
                    }
                }
                Some(AudioChunk::CommitUtterance) => {
                    println!(
                        "[Translate] Committing utterance ({} chunks so far, WS stays open)",
                        chunk_count
                    );
                    let msg = json!({
                        "type": "session.input_audio_buffer.commit"
                    });
                    if let Err(e) = write.send(Message::Text(msg.to_string().into())).await {
                        eprintln!("[Translate] Commit send failed: {}", e);
                        let _ = event_tx_clone
                            .send(TranslateEvent::Error(format!("Commit send failed: {}", e)));
                        break;
                    }
                }
                Some(AudioChunk::End) | None => {
                    println!(
                        "[Translate] Session ending ({} chunks), waiting for server to drain...",
                        chunk_count
                    );
                    // 最後の commit を送ってから drain 待ち
                    let commit = json!({ "type": "session.input_audio_buffer.commit" });
                    let _ = write.send(Message::Text(commit.to_string().into())).await;
                    tokio::time::sleep(tokio::time::Duration::from_secs(3)).await;
                    println!("[Translate] Closing WebSocket");
                    let _ = write.send(Message::Close(None)).await;
                    break;
                }
            }
        }
    });

    // 受信タスク: サーバーイベントを処理
    println!("[Translate] Listening for server events...");
    while let Some(msg) = read.next().await {
        match msg {
            Ok(Message::Text(text)) => {
                if let Ok(event) = serde_json::from_str::<Value>(&text) {
                    let event_type = event["type"].as_str().unwrap_or("unknown");
                    match event_type {
                        "session.output_transcript.delta" => {
                            if let Some(delta) = event["delta"].as_str() {
                                print!("[Translate] transcript delta: {:?}", delta);
                                let _ = event_tx.send(TranslateEvent::TextDelta(delta.to_owned()));
                            }
                        }
                        "session.created" | "session.updated" => {
                            println!("[Translate] event: {}", event_type);
                        }
                        "error" => {
                            let err_msg = event["error"]["message"]
                                .as_str()
                                .unwrap_or("Unknown error")
                                .to_string();
                            eprintln!("[Translate] Server error: {}", err_msg);
                            let _ = event_tx.send(TranslateEvent::Error(err_msg));
                        }
                        "session.output_audio.delta" => {
                            let mut e = event.clone();
                            e["delta"] = serde_json::Value::String("...".to_string());
                            println!("[Translate] event: session.output_audio.delta body={}", e);
                        }
                        other => {
                            println!("[Translate] event: {} body={}", other, event);
                        }
                    }
                } else {
                    eprintln!("[Translate] Failed to parse JSON: {}", text);
                }
            }
            Ok(Message::Close(frame)) => {
                println!("[Translate] WebSocket closed by server: {:?}", frame);
                break;
            }
            Err(e) => {
                eprintln!("[Translate] WebSocket receive error: {}", e);
                break;
            }
            _ => {}
        }
    }

    println!("[Translate] Session ended");
    let _ = event_tx.send(TranslateEvent::Disconnected);
    send_task.abort();
}

fn f32_to_pcm16(samples: &[f32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(samples.len() * 2);
    for &s in samples {
        let clamped = s.clamp(-1.0, 1.0);
        let v = if clamped < 0.0 {
            (clamped * 32768.0) as i16
        } else {
            (clamped * 32767.0) as i16
        };
        out.extend_from_slice(&v.to_le_bytes());
    }
    out
}
