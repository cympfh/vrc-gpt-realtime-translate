# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## Project Overview

**vrc-gpt-realtime-translate** は Windows 11 向け Rust 製 GUI アプリ。マイク音声をリアルタイムで OpenAI の gpt-realtime-translate API に送り、翻訳結果を VRChat の OSC チャットボックスへ逐次送信する。

参考実装: `~/git/winh/` (同じ技術スタックの音声文字起こしアプリ)

## Architecture

```
src/
├── main.rs          # GUI、状態管理、メインループ
├── audio.rs         # マイク入力、無音検出
├── config.rs        # 設定管理 (TOML 永続化)
├── translate.rs     # OpenAI gpt-realtime-translate WebSocket クライアント
└── osc.rs           # VRChat OSC 送信
```

## Core Features

### 設定画面

`$CONFIG_DIR/.vrc_gpt_realtime_translate/config.toml` に保存。

| 設定項目 | デフォルト | 備考 |
|---------|----------|------|
| OpenAI API Key | (必須) | 空ならエラー表示 |
| マイク入力 | システム既定 | 利用可能デバイス一覧から選択 |
| 無音閾値 `alpha` | - | dB 単位、無音判定 |
| 無音継続時間 | - | 秒単位、これだけ無音が続いたら発話終了 |
| 発話閾値 `beta` | - | dB 単位、発話判定 (assert: alpha < beta) |
| VRChat OSC ポート | 9000 | UDP |
| 翻訳元言語 | "auto" | - |
| 翻訳先言語 | "en" | - |

### リアルタイム処理フロー

1. マイク音量が `beta` を超えたら発話開始と判定
2. OpenAI gpt-realtime-translate に WebSocket でストリーミング送信
3. 翻訳結果を逐次受信 → VRChat OSC `/chatbox/input` へ送信
4. 音量が `alpha` を下回って設定時間以上続いたら発話終了、ストリーミング終了

### VRChat OSC プロトコル

- UDP, デフォルトポート 9000
- チャットボックス送信: `/chatbox/input` に `[message, true, notify]`
- タイピング表示: `/chatbox/typing` に `bool`

## Development Commands

```bash
# Windows 向けビルド (WSL から)
cargo build --target x86_64-pc-windows-gnu
cargo build --release --target x86_64-pc-windows-gnu

# ローカルテスト用 (Linux)
cargo build
cargo run

# コード品質
cargo fmt --all
cargo clippy --all-targets --all-features -- -D warnings
```

## Key Dependencies

winh から流用可能なもの:

- **GUI**: `eframe 0.29`, `egui 0.29`
- **Audio**: `cpal 0.15`
- **WebSocket**: `tokio-tungstenite 0.24`
- **OSC**: `rosc 0.10`
- **Config**: `serde 1.0`, `toml`
- **Async**: `tokio 1`
- **Build**: `winres 0.1` (Windows アイコン)

## External APIs

### OpenAI gpt-realtime-translate

- WebSocket ストリーミング API
- 参考: https://developers.openai.com/api/docs/models/gpt-realtime-translate
- 音声データをストリーミングで送信し、翻訳テキストをリアルタイムに受信

### VRChat OSC

- UDP プロトコル
- 参考実装: `~/bin/vrchatbox`
- `rosc` クレートで送信
