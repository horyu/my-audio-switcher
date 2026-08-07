# my-audio-switcher

Windows 11向けの小さなRust製オーディオ制御CLIです。再生デバイスの一覧・既定デバイス変更と、現在の既定再生デバイス上にあるアプリのAudio Sessionのミュート操作を行えます。

## ビルド

Windows 11のMSVC Rust環境で実行します。

```powershell
cargo build --release
```

生成物は `target\release\mas.exe` です。正式名称は **my-audio-switcher**、CLIの略称は `mas` です。

## 使用例

```powershell
# 有効な再生デバイスと既定ロールを表示
mas device list

# 指定IDをConsoleロールの既定再生デバイスに設定（--role省略時の既定値）
mas device set-default --id "{0.0.0.00000000}.{...}"

# 指定IDを各ロールの既定再生デバイスに設定
mas device set-default --id "{...}" --role communications

# 同じ指定を--roleの繰り返しでも記述可能
mas device set-default --id "{...}" --role console --role multimedia

# 3ロールすべての既定再生デバイスに設定
mas device set-default --id "{...}" --role console,multimedia,communications

# 現在のConsole既定再生デバイス上のSessionを表示
mas session list

# firefox.exeに一致するSessionを操作
mas session mute --process firefox.exe
mas session unmute --process firefox.exe
mas session mute-toggle --process firefox.exe

# スクリプト向けJSON出力
mas --json session list
```

`--json` 指定時は、成功・エラー・部分失敗を含めstdoutへJSONを1件だけ出力します。診断はstderrに出力されます。

## 制約

- 対応対象はWindows 11、再生（render）デバイスのみです。録音デバイスは扱いません。
- セッション操作の対象は `eRender` / `eConsole` の現在の既定デバイスだけです。既定変更前のデバイスなど、別のendpointに残っているSessionは表示・操作しません。
- 同一プロセスでも複数のAudio Sessionが存在し得ます。一致したSessionはすべて操作します。
- Audio Sessionをまだ作っていないアプリ、排他モードのストリーム、プロセス名を解決できないSessionはプロセス名指定の操作対象外です。
- `mute-toggle` と複数Sessionの操作は原子的ではありません。途中失敗時は終了コード5と個別結果を返します。

既定デバイス変更には、Windowsが公開していない `IPolicyConfig::SetDefaultEndpoint` COMインターフェイスを使用しています。このインターフェイスは将来のWindows更新で動作しなくなる可能性があります。複数roleの変更は原子的な操作ではありません。

## 終了コード

| コード | 意味 |
| --- | --- |
| 0 | 成功 |
| 1 | 実行エラー、既定デバイスまたはSessionの列挙失敗 |
| 2 | CLI引数エラー |
| 3 | 指定IDが見つからない、または有効な再生デバイスではない |
| 4 | 指定プロセスのAudio Sessionがない |
| 5 | 一部Sessionだけ変更に失敗 |
