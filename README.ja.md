# Offload

[English](README.md) · [简体中文](README.zh-CN.md) · 日本語

カメラのメモリーカードを挿すだけで、写真や動画を SSD へ自動バックアップ。すべてのファイルを検証したあと、カードを自動で取り出します。

## 特長

- **完全自動**：メニューバー（macOS）またはシステムトレイ（Windows）に常駐し、カードを挿すだけで操作は不要
- **差分コピーのみ**：同じカードをもう一度挿しても、前回以降に新しく撮影したファイルだけをバックアップ
- **1 件ずつ検証**：コピー後に SSD から読み戻して照合し、すべて一致した場合のみカードを取り出し
- **日付ごとに整理**：`年/月/日` フォルダに自動分類。カメラ機種名やカード名（日付の前後）を含めたり、カスタムテンプレートも利用可能
- **元カードは読み取り専用**：メモリーカード上のファイルを変更・削除することは一切ありません
- **オプションの Google ドライブ自動バックアップ**：ローカル検証の完了後、最小権限（`drive.file`）のみで写真をバックグラウンド送信可能
- **日・中・英の 3 言語対応**：日本語・簡体字中国語・英語に対応（デフォルトで OS の言語設定に追従、設定からいつでも切り替え可能）

## インストール

### macOS

1. 最新版の **[Offload.dmg](https://github.com/Kan1aSorata/Offload/releases/latest/download/Offload.dmg)** をダウンロード（過去のバージョンは [Releases](https://github.com/Kan1aSorata/Offload/releases)）
2. DMG を開き、**Offload** を「アプリケーション」フォルダへドラッグ
3. macOS 12 以降に対応（Apple Silicon / Intel ユニバーサルバイナリ）
4. アンインストールする場合は Offload を終了し、「アプリケーション」からゴミ箱へ移動します

### Windows

1. 最新版の **[Offload-Setup.exe](https://github.com/Kan1aSorata/Offload/releases/latest/download/Offload-Setup.exe)** をダウンロード（過去のバージョンは [Releases](https://github.com/Kan1aSorata/Offload/releases)）
2. インストーラーを実行します（Windows 10 / 11 x64、ユーザー単位インストールのため管理者権限は不要）
3. アンインストールする場合は「設定 › アプリ › インストールされているアプリ › Offload › アンインストール」を実行します

## 使い方

1. 初回起動時に、バックアップ先の SSD とフォルダを選択します
2. カメラのメモリーカードを挿入すると、メニューバー / システムトレイのアイコンに進捗が表示されます
3. 完了すると通知が届き、カードが自動で取り出されるのでそのまま抜けます

バックアップ後のフォルダ構成の例：

```text
Cards/
└── 2026/
    └── 10/
        └── 20/
            ├── DSC01234.ARW
            ├── DSC01234.JPG
            └── C0070.MP4
```

## よくある質問

**カードを挿すと「写真」アプリも開いてしまいます（macOS）**  
「イメージキャプチャ」を開き、カメラのカードを選択して「このカメラを接続時に開くアプリケーション」を「割り当てなし」に設定してください。

**初回に「リムーバブルボリュームへのアクセス」の許可を求められました（macOS）**  
「許可」をクリックしてください。メモリーカードの読み込みと SSD への書き込みに必要です。設定で Google ドライブ同期を明示的に有効にしない限り、ファイルが外部へアップロードされることはありません。

**カード挿入時に Windows の自動再生ポップアップが出ます（Windows）**  
「設定 › Bluetooth とデバイス › 自動再生」で、リムーバブルドライブおよびメモリーカードを「何もしない」に設定してください。

**バックアップ途中でカードや SSD が抜けた場合はどうなりますか？**  
すでに検証が完了したファイルはそのまま保持され、途中の仮ファイルは自動で削除されます。再接続すると完了済みファイルをスキップして続きから再開します。

**SSD の空き容量が足りない場合は？**  
コピー開始前に空き容量を確認します。不足している場合はコピーを行わずカードも取り出さず、あとどれだけ容量が必要かを通知します。

## Code signing policy（コード署名ポリシー）

- **Windows**：Free code signing provided by [SignPath.io](https://about.signpath.io), certificate by [SignPath Foundation](https://signpath.org).
- **macOS**：Apple Developer ID で署名し、Apple の公証（Notarization）を通過しています。
- **チームロール**：
  - コミッター・レビュアー（Committers and reviewers）：[Kan1aSorata](https://github.com/Kan1aSorata)
  - 署名承認者（Approvers）：[Kan1aSorata](https://github.com/Kan1aSorata)
- **プライバシーポリシー**：ユーザーまたはインストール・操作を行う本人が明示的に要求しない限り、本プログラムがいかなるネットワークシステムへも情報を送信することはありません。既定ではすべての処理がローカルで完結し、テレメトリや開発者サーバーへの送信はありません。設定で Google ドライブ同期を明示的に接続・有効化した場合のみ、`drive.file` 権限で Google Drive API と直接通信し、選択したバックアップファイルをユーザー自身の Google ドライブへアップロードします（[Google プライバシーポリシー](https://policies.google.com/privacy) が適用されます）。

## 開発

ビルド・デバッグ・内部設計の詳細は [開発ドキュメント](docs/DEVELOPMENT.ja.md) をご覧ください。

## ライセンス

[MIT](LICENSE)
