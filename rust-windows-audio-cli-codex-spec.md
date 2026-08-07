# Rust製 Windows オーディオ制御CLI 実装依頼書

## 1. 目的

Windows上で動作する、依存と機能を必要最低限に絞ったRust製CLIを実装する。

必要な機能は次の2つだけとする。

1. 再生オーディオエンドポイント一覧の表示と既定の再生デバイスの切り替え
2. 現在の既定の再生デバイスにある、特定アプリケーションのAudio Sessionのミュート状態の取得・切り替え

常駐、GUI、音量変更、イベント監視、ホットキー登録、録音・再生処理は実装しない。

## 2. 想定CLI

正式名称は **my-audio-switcher**、バイナリ名およびCLIコマンド名は略称の `mas` とする。

```powershell
# 有効な再生デバイスを一覧表示
mas device list

# 指定IDを既定の再生デバイスに設定
mas device set-default --id "{0.0.0.00000000}.{...}"

# Console / Multimedia を一度に設定
mas device set-default --id "{...}" --role console,multimedia

# Audio Session一覧を表示
mas session list

# 現在の既定再生デバイス上で firefox.exe に属する全セッションのミュート状態を反転
mas session mute-toggle --process firefox.exe

# 明示的なmute/unmuteも低コストなので実装してよい
mas session mute --process firefox.exe
mas session unmute --process firefox.exe
```

出力は人間が読みやすいテキストを既定とし、スクリプト利用のために `--json` も実装する。
`--json` は全サブコマンドで利用可能なグローバルフラグとする。

`device set-default --role` の既定値は `console` とする。`--role` はカンマ区切りまたは繰り返し指定で複数指定できる。指定が重複したroleは1回だけ適用する。`session` サブコマンドが対象にする既定再生デバイスも `eConsole` とする。

## 3. スコープ

### 必須

- Windows 11のデスクトップ環境
- x86_64-pc-windows-msvc
- Rust stable
- `windows` crateを使ったWin32/COM呼び出し
- COM初期化と確実な後始末
- 有効なrenderエンドポイントの一覧
- エンドポイントIDとFriendly Nameの表示
- Console / Multimedia / Communicationsのどれが既定か表示
- endpoint IDによる既定デバイス変更
- 現在の既定再生デバイス（`eConsole`）上のAudio Session列挙
- SessionからPIDを取得
- PIDから実行ファイル名を解決
- 指定した実行ファイル名に一致する全Audio Sessionのmute取得・変更
- 一致セッションが0件の場合は非ゼロ終了
- 複数セッションに一致した場合は全件操作

### 対象外

- GUI、タスクトレイ、常駐
- 音量変更
- デバイスの有効化・無効化
- 録音（capture）デバイスの一覧・既定デバイス変更
- アプリごとの出力先変更
- Audio Session生成待ち
- 排他モード音声の制御
- セッション追加通知
- UWP Package Family Nameによる検索
- 管理者権限を前提にした実装

## 4. Windows API構成

## 4.1 COM初期化

使用API:

- `CoInitializeEx`
- `CoUninitialize`

CLIは単一スレッドで同期処理するため、`COINIT_MULTITHREADED` または `COINIT_APARTMENTTHREADED` のどちらでも成立する。実装を単純化するため、既存実装との相性を確認したうえで一方に固定する。

推奨:

```text
CoInitializeEx(None, COINIT_MULTITHREADED)
```

成功時だけDropで `CoUninitialize` を呼ぶRAIIガードを作る。`S_FALSE` も成功扱いで、対応する `CoUninitialize` が必要。`RPC_E_CHANGED_MODE` はエラーとして返す。

公式資料:

- https://learn.microsoft.com/windows/win32/api/combaseapi/nf-combaseapi-coinitializeex

## 4.2 オーディオデバイス列挙

使用COMクラス・インターフェイス:

- `MMDeviceEnumerator`
- `IMMDeviceEnumerator`
- `IMMDeviceCollection`
- `IMMDevice`
- `IPropertyStore`

使用メソッド:

```text
CoCreateInstance(MMDeviceEnumerator)
IMMDeviceEnumerator::EnumAudioEndpoints
IMMDeviceCollection::GetCount
IMMDeviceCollection::Item
IMMDevice::GetId
IMMDevice::OpenPropertyStore
IPropertyStore::GetValue(PKEY_Device_FriendlyName)
```

列挙条件:

```text
dataFlow:
  eRender

stateMask:
  DEVICE_STATE_ACTIVE
```

必要情報:

```rust
struct AudioDevice {
    id: String,
    friendly_name: String,
    flow: Flow,
    default_roles: Vec<Role>,
}
```

Friendly Nameは `PKEY_Device_FriendlyName` を読む。

PROPVARIANTは使用後に `PropVariantClear` する。`IMMDevice::GetId` が返す文字列は、使用するRust bindingの所有権処理を確認し、必要なら `CoTaskMemFree` 相当の解放が行われる型へ変換する。

公式資料:

- https://learn.microsoft.com/windows/win32/api/mmdeviceapi/nf-mmdeviceapi-immdeviceenumerator-enumaudioendpoints
- https://learn.microsoft.com/windows/win32/api/mmdeviceapi/nf-mmdeviceapi-immdevice-getid
- https://learn.microsoft.com/windows/win32/api/mmdeviceapi/nf-mmdeviceapi-immdevice-openpropertystore
- https://learn.microsoft.com/windows/win32/coreaudio/pkey-device-friendlyname

## 4.3 現在の既定デバイス取得

使用メソッド:

```text
IMMDeviceEnumerator::GetDefaultAudioEndpoint(dataFlow, role)
```

組み合わせ:

```text
dataFlow:
  eRender

role:
  eConsole
  eMultimedia
  eCommunications
```

各組み合わせのendpoint IDを取得し、一覧上のデバイスへ既定ロールとして付与する。captureの既定デバイスは取得しない。

デバイスが存在しない組み合わせでは `ERROR_NOT_FOUND` 相当を許容し、一覧処理全体を失敗させない。

公式資料:

- https://learn.microsoft.com/windows/win32/api/mmdeviceapi/nf-mmdeviceapi-immdeviceenumerator-getdefaultaudioendpoint

## 4.4 既定デバイス変更

### 重要

Windows Core Audioには、一般デスクトップアプリが既定エンドポイントを変更するための正式な公開APIがない。

実装では、Windows内部および既存ツールで広く利用されている未公開COMインターフェイスを利用する。

使用インターフェイス:

```text
IPolicyConfig
IPolicyConfig::SetDefaultEndpoint
```

既存実装で利用されているGUID:

```text
IID_IPolicyConfig
F8679F50-850A-41CF-9C72-430F290290C8

CLSID_CPolicyConfigClient
870AF99C-171D-4F9E-AF0D-E63DF40C2BC9
```

呼び出し:

```text
CoCreateInstance(CLSID_CPolicyConfigClient)
IPolicyConfig::SetDefaultEndpoint(device_id, role)
```

`IPolicyConfig` は公開Windows SDK bindingに存在しない可能性が高いため、`windows_core::imp::define_interface!` などを使って必要なvtableだけ宣言する。

vtableは `SetDefaultEndpoint` より前にあるメソッドのスロット数を正しく維持する必要がある。不要メソッドを呼び出さないダミー関数ポインタとして定義してよい。

複数role指定時は、指定順に次を呼ぶ。

```text
eConsole
eMultimedia
eCommunications
```

途中で失敗した場合は非ゼロ終了し、どのroleで失敗したか表示する。原子的な変更ではないことをREADMEに明記する。

このインターフェイスは未公開であり、将来のWindows更新で壊れる可能性をREADMEに明記する。

参考実装:

- https://github.com/ganlvtech/rust-audio-switcher/blob/main/src/main.rs

## 4.5 Audio Session列挙

### エンドポイントの選び方

`session` サブコマンドは、`GetDefaultAudioEndpoint(eRender, eConsole)` で得た現在の既定再生デバイスだけを対象にする。既定デバイス以外に残っているセッション、および既定デバイス変更前にアプリが作成したセッションは表示・操作しない。

対象endpointについて次を実行する。

```text
IMMDevice::Activate(IID_IAudioSessionManager2)
IAudioSessionManager2::GetSessionEnumerator
IAudioSessionEnumerator::GetCount
IAudioSessionEnumerator::GetSession(index)
QueryInterface / cast to IAudioSessionControl2
QueryInterface / cast to ISimpleAudioVolume
```

使用インターフェイス:

- `IAudioSessionManager2`
- `IAudioSessionEnumerator`
- `IAudioSessionControl`
- `IAudioSessionControl2`
- `ISimpleAudioVolume`

公式資料:

- https://learn.microsoft.com/windows/win32/api/audiopolicy/nn-audiopolicy-iaudiosessionmanager2
- https://learn.microsoft.com/windows/win32/api/audiopolicy/nf-audiopolicy-iaudiosessionmanager2-getsessionenumerator
- https://learn.microsoft.com/windows/win32/api/audiopolicy/nn-audiopolicy-iaudiosessionenumerator
- https://learn.microsoft.com/windows/win32/api/audiopolicy/nf-audiopolicy-iaudiosessionenumerator-getsession

## 4.6 Sessionからプロセスを特定

使用メソッド:

```text
IAudioSessionControl2::GetProcessId
```

取得したPIDについて:

```text
OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid)
QueryFullProcessImageNameW
CloseHandle
```

フルパスから最後のファイル名を取得し、`firefox.exe` のような指定値とASCII case-insensitiveで比較する。

Windowsの通常の実行ファイル名比較として、少なくとも大小文字は無視する。パス全体を指定する機能は不要。

取得できないプロセスは警告対象ではあるが、全処理を失敗させずスキップする。

考慮事項:

- System Sounds Sessionは通常のプロセスとして扱えない
- プロセスが列挙中に終了する可能性がある
- 権限不足でプロセスパスを取得できない可能性がある
- `GetProcessId` が `AUDCLNT_S_NO_SINGLE_PROCESS` を返す場合でもPID値は利用できる
- PID 0や解決不能なPIDはスキップする

公式資料:

- https://learn.microsoft.com/windows/win32/api/audiopolicy/nf-audiopolicy-iaudiosessioncontrol2-getprocessid
- https://learn.microsoft.com/windows/win32/api/winbase/nf-winbase-queryfullprocessimagenamew

## 4.7 ミュート取得・変更

対象Sessionの `IAudioSessionControl2` を `ISimpleAudioVolume` へcastする。

使用メソッド:

```text
ISimpleAudioVolume::GetMute
ISimpleAudioVolume::SetMute
```

toggle:

```text
current = GetMute()
SetMute(!current, null_event_context)
```

明示操作:

```text
mute   -> SetMute(true, null_event_context)
unmute -> SetMute(false, null_event_context)
```

同じプロセス名に複数Sessionが一致した場合:

- `mute`: 全Sessionをtrue
- `unmute`: 全Sessionをfalse
- `mute-toggle`: 各Sessionを個別に反転

toggleで全Sessionを一つの状態に統一しない。現在値が混在している場合も、それぞれを反転する。

`ISimpleAudioVolume` は共有モードAudio Session用であり、排他モードストリームには効かない。

公式資料:

- https://learn.microsoft.com/windows/win32/api/audioclient/nn-audioclient-isimpleaudiovolume
- https://learn.microsoft.com/windows/win32/api/audioclient/nf-audioclient-isimpleaudiovolume-getmute
- https://learn.microsoft.com/windows/win32/api/audioclient/nf-audioclient-isimpleaudiovolume-setmute

## 5. Rust依存関係

必要最低限の候補:

```toml
[dependencies]
anyhow = "1"
clap = { version = "4", features = ["derive"] }
serde = { version = "1", features = ["derive"] }
serde_json = "1"

windows = { version = "<current-stable>", features = [
  "Win32_Devices_FunctionDiscovery",
  "Win32_Foundation",
  "Win32_Media_Audio",
  "Win32_System_Com",
  "Win32_System_Com_StructuredStorage",
  "Win32_System_Threading",
] }
windows-core = "<windowsと互換のversion>"
```

実際のfeatures名は採用した `windows` crateバージョンで確認し、不要featureを削除する。

`windows-core` を直接追加せず `windows::core` だけで未公開インターフェイスを定義できるなら、直接依存を避ける。

ログcrate、async runtime、GUIライブラリ、通知ライブラリは追加しない。

## 6. 推奨モジュール構成

```text
src/
  main.rs
  cli.rs
  com.rs
  device.rs
  policy_config.rs
  session.rs
  process.rs
  output.rs
```

責務:

```text
cli.rs
  clap定義、引数検証

com.rs
  COM初期化RAII

device.rs
  endpoint列挙、ID、Friendly Name、既定role取得

policy_config.rs
  未公開IPolicyConfig定義、SetDefaultEndpoint

session.rs
  既定render endpoint（eConsole）のSession列挙、mute操作

process.rs
  PIDからexe名取得

output.rs
  text/json出力DTO
```

小規模実装なので、過度な抽象化やtrait化は避ける。

## 7. JSON出力案

### device list

```json
{
  "devices": [
    {
      "id": "{0.0.0.00000000}.{...}",
      "name": "Speakers (USB Audio)",
      "flow": "render",
      "defaultRoles": ["console", "multimedia"]
    }
  ]
}
```

### session list

```json
{
  "sessions": [
    {
      "endpointId": "{0.0.0.00000000}.{...}",
      "endpointName": "Speakers (USB Audio)",
      "pid": 1234,
      "process": "firefox.exe",
      "muted": false,
      "error": null
    }
  ]
}
```

プロセス名を解決できないSessionも一覧には含め、`process` は `null`、PIDを取得できない場合の `pid` も `null` とする。ミュート状態を取得できない場合は `muted` を `null`、`error` に理由を設定し、残りのSessionの列挙を継続する。System Sounds Sessionも同様に表示対象とするが、プロセス名指定のミュート操作では一致対象にしない。

### mute操作

```json
{
  "process": "firefox.exe",
  "matched": 2,
  "changed": 2,
  "sessions": [
    {
      "pid": 1234,
      "endpointId": "{...}",
      "before": false,
      "after": true,
      "error": null
    }
  ]
}
```

JSON指定時は進捗や警告をstdoutへ混ぜない。警告はstderrへ出す。成功・失敗を問わず、JSON指定時のstdoutは次の形式の有効なJSONをちょうど1件出力する。

```json
{
  "error": {
    "code": 4,
    "message": "指定プロセスに一致するAudio Sessionがありません"
  }
}
```

成功時のJSONには `error` を含めない。部分失敗時は、操作結果のJSONに `failed` と各Sessionの `error` を含め、終了コード5とする。

## 8. 終了コード

```text
0  成功
1  一般的な実行エラー
2  CLI引数エラー（clap既定）
3  指定デバイスIDが見つからない、または有効な再生デバイスではない
4  指定プロセスに一致するAudio Sessionがない
5  一部の一致Sessionだけ変更に失敗した
```

既定再生デバイスまたはそのSessionの列挙に失敗した場合は終了コード1とし、終了コード4（一致なし）を返してはならない。一部成功時は、成功件数・失敗件数をstderrまたはJSONへ含めて終了コード5とする。

## 9. 実装上の注意

### Audio Sessionは実行中アプリ一覧ではない

音を一度も出しておらずAudio Sessionを作っていないアプリは見つからない。CLIが新しいSessionを生成したり待機したりしない。

### 既定デバイス切り替え後の既存アプリ

既定デバイスを変更しても、既存アプリが直ちに新しいendpointへ移動する保証はない。本CLIはアプリ別ルーティングを行わない。

### 同名プロセス

同じexe名の複数PIDはすべて対象にする。PID指定機能は初期スコープ外だが、内部DTOにはPIDを保持する。

### 複数Audio Session

同じプロセスでも、タブ・ストリーム・実装に応じて複数Sessionを持つ可能性がある。そのため、現在の既定再生デバイス上で一致したSessionは最初の1件だけでなく全件操作する。別のendpoint上のSessionは対象外である。

### 変更中の列挙

Sessionやdeviceが列挙中に消える可能性がある。個別要素の失敗を収集し、可能な限り残りを処理する。

### ミュート変更の非原子性

`mute-toggle` の `GetMute` と `SetMute` の間、または複数Sessionの変更途中に外部から状態が変わる可能性がある。操作は原子的ではなくベストエフォートであり、部分失敗時は終了コード5とSessionごとの結果を返す。

### 管理者権限

通常ユーザーで動作することを目標とする。管理者権限を要求するmanifestを付けない。

### unsafe境界

Win32/COM呼び出しを小さな関数へ閉じ込め、CLI処理に生ポインタを露出させない。

## 10. テスト要件

Win32依存部分を無理に完全mock化しない。純粋関数と実機integration testを分ける。

### Unit test

- role文字列のparse
- Windowsパスからexe名抽出
- exe名のcase-insensitive比較
- JSONシリアライズ
- 複数Sessionのtoggle結果集計
- 終了コード判定

### 手動integration test

1. `device list` で有効な再生デバイスだけが表示される
2. Friendly Nameとendpoint IDがWindows設定画面のデバイスと対応する
3. `device set-default` 後に `device list` の既定roleが変わる
4. Console/Multimedia/Communicationsを個別に変更できる
5. Firefox等で音声再生後、`session list` に表示される
6. `mute-toggle --process firefox.exe` で音が消える
7. 再実行で音が戻る
8. 同名プロセス・複数Sessionをすべて変更する
9. 存在しないexe名で終了コード4になる
10. 既定ではないrender endpoint上のSessionは列挙・操作対象にならない
11. プロセス名を解決できないSessionが `process: null` で表示される
12. JSONモードでは成功・エラー・部分失敗のいずれもstdoutが有効なJSONだけになる
13. 実機integration testはCIの自動テストとは別に、Windows 11実機で実施・記録する

## 11. 完了条件

- `cargo fmt --check` が通る
- `cargo clippy --all-targets --all-features -- -D warnings` が通る
- `cargo test` が通る
- `cargo build --release` がWindows 11のMSVC環境で通る
- READMEにインストール、使用例、制約を記載
- 未公開 `IPolicyConfig` 使用のリスクをREADMEに明記
- 不要な依存、常駐処理、イベント監視を含まない
- releaseバイナリ単体でCLIとして動作する

## 12. Codexへの依頼文

以下をCodexへ渡して作業を開始すること。

---

このリポジトリに、`Rust製 Windows オーディオ制御CLI 実装依頼書`の仕様に従うCLIを実装してください。

実装前にリポジトリを確認し、既存コードやAGENTS.mdがある場合はそれに従ってください。新規リポジトリの場合はCargo binary projectとして構成してください。

優先順位は次のとおりです。

1. Windows 11で確実にビルドできること
2. `device list`
3. `device set-default`
4. `session list`
5. `session mute` / `unmute` / `mute-toggle`
6. JSON出力
7. テストとREADME

Windows APIには `windows` crateを使用してください。既定デバイス変更には公開APIがないため、必要最小限の `IPolicyConfig::SetDefaultEndpoint` COM定義をローカルに実装してください。それ以外は公開されているMMDevice API、Audio Session API、Process APIを使用してください。

アプリ別ミュートでは、`GetDefaultAudioEndpoint(eRender, eConsole)` で得た現在の既定再生デバイスだけを列挙してください。そのendpoint上で同じexe名に属する複数PID・複数Audio Sessionが見つかった場合はすべて対象にしてください。別のendpoint上のSessionは対象外です。

`device set-default --role` の既定値は `console` としてください。`--role` はカンマ区切りまたは繰り返し指定で複数指定可能とし、重複するroleは1回だけ適用してください。指定IDが見つからない場合、または有効な再生デバイスではない場合は終了コード3にしてください。既定再生デバイスまたはSessionの列挙に失敗した場合は終了コード1とし、終了コード4（一致なし）と区別してください。

`--json` 指定時は、成功・エラー・部分失敗のすべてでstdoutへ有効なJSONをちょうど1件だけ出力してください。プロセス名を解決できないSessionは `session list` に `process: null` で表示し、プロセス名指定のミュート操作では対象外にしてください。操作は原子的ではないため、部分失敗時は終了コード5とSessionごとの結果を返してください。

実装後は以下を実行し、失敗があれば修正してください。

```powershell
cargo fmt --check
cargo clippy --all-targets --all-features -- -D warnings
cargo test
cargo build --release
```

最後に、変更ファイル、設計上の判断、未公開APIに関する制約、実行した検証と結果を簡潔に報告してください。

---
