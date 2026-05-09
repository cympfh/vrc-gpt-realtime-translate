# vrc-gpt-realtime-translate

マイク音声を OpenAI の gpt-realtime-translate API でリアルタイム翻訳し、VRChat のチャットボックスへ逐次送信する Windows 向け GUI アプリ。

## 必要なもの

- Windows 11
- OpenAI API キー（gpt-realtime-translate へのアクセス権が必要）
- VRChat（OSC が有効になっていること）

## セットアップ

1. リリースページから `vrc-gpt-realtime-translate.exe` をダウンロード
2. 起動して ⚙ ボタンから設定画面を開く
3. OpenAI API Key を入力して Save

## 使い方

1. VRChat を起動（OSC を有効化しておく）
2. アプリの **▶ Start Listening** を押す
3. 話すと自動検出 → 翻訳 → VRChat チャットボックスへ送信
4. 止めるときは **■ Stop**

### 言語の切り替え

メイン画面下部のボタンで翻訳元・翻訳先を即座に変更できる。

| 翻訳元 | 翻訳先 |
|--------|--------|
| auto / JA / EN / ZH / KO | JA / EN / ZH / KO / FR / DE / ES / PT |

## 設定項目

⚙ から開く Settings ウィンドウで設定。Save で保存される。

| 項目 | デフォルト | 説明 |
|------|-----------|------|
| OpenAI API Key | (必須) | - |
| Input Device | 既定のデバイス | マイクデバイスの選択 |
| 無音閾値 α | -40.0 dBFS | これを下回ると「無音」と判定 |
| 無音継続時間 | 1.5 秒 | α 以下がこの時間続いたら発話終了 |
| 発話閾値 β | -20.0 dBFS | これを超えると「発話」と判定 |
| VRChat OSC Port | 9000 | VRChat の OSC 受信ポート |
| 翻訳元言語 | auto | BCP-47 言語コードまたは "auto" |
| 翻訳先言語 | en | BCP-47 言語コード |

> α < β の条件を満たさないと Save できない。

### 自動キャリブレーション

環境ノイズや声量に合わせて α・β を自動設定する。

1. Settings → **▶ 自動キャリブレーション開始**
2. 「3秒間話してください」→ 普通に話す（β が設定される）
3. 「3秒間黙ってください」→ 黙る（α が設定される）
4. 完了後 Save

## 音量メーター

メイン画面上部のバーでリアルタイム音量を確認できる。

- 青線: α（無音閾値）
- 赤線: β（発話閾値）
- バーが赤線を超えると緑色（発話検出中）

## ライセンス

このアプリケーションには以下のフォントが含まれています。

| フォント | ライセンス |
|---------|-----------|
| [Noto Sans JP](https://fonts.google.com/noto/specimen/Noto+Sans+JP) | [SIL Open Font License 1.1](https://scripts.sil.org/OFL) |
| [Noto Sans SC](https://fonts.google.com/noto/specimen/Noto+Sans+SC) | [SIL Open Font License 1.1](https://scripts.sil.org/OFL) |
